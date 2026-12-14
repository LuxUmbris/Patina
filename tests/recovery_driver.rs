use std::{fs, process::Command};

#[test]
fn driver_does_not_emit_rust_or_fall_back_to_another_compiler() {
    let scratch = tempfile::tempdir().unwrap();
    let source = scratch.path().join("main.ptn");
    let output = scratch.path().join("main.rs");
    fs::write(&source, "fn main() {}\n").unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_patinac"))
        .args(["emit", "rust"])
        .arg(&source)
        .arg("-o")
        .arg(&output)
        .env("PATH", scratch.path())
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("unsupported emission kind `rust`"));
    assert!(!output.exists());
}

#[test]
fn mir_exposes_typed_branch_edges_without_a_backend_tool() {
    let scratch = tempfile::tempdir().unwrap();
    let source = scratch.path().join("choose.ptn");
    let output = scratch.path().join("choose.mir");
    fs::write(
        &source,
        "fn choose(flag: bool, input: i32) -> i32 { if flag { input } else { -7 } }",
    )
    .unwrap();
    invoke(&["emit", "mir"], &source, Some(&output), true);
    let dump = fs::read_to_string(output).unwrap();
    for line in [
        "fn @0 choose(%0: bool, %1: i32) -> i32 {",
        "    branch %0 -> bb1, bb2",
        "    goto bb3(%1)",
        "    goto bb3(-7)",
        "  bb3(%2: i32):",
        "    return %2",
    ] {
        assert!(dump.lines().any(|actual| actual == line), "{dump}");
    }
}

#[test]
#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
fn typed_calls_and_branch_values_reach_native_execution() {
    let scratch = tempfile::tempdir().unwrap();
    let source = scratch.path().join("main.ptn");
    fs::write(&source, include_str!("../examples/scalars.ptn")).unwrap();
    let object = scratch.path().join("main.o");
    let _ = invoke(&["emit", "obj"], &source, Some(&object), true);
    let elf = fs::read(&object).unwrap();
    assert_eq!(&elf[..6], b"\x7fELF\x02\x01");
    assert_eq!(&elf[16..20], &[1, 0, 62, 0]); // ELF relocatable, x86-64.
    let exe = scratch.path().join("main");
    let _ = invoke(&["build"], &source, Some(&exe), true);
    assert_eq!(Command::new(exe).status().unwrap().code(), Some(42));
}

#[test]
fn checker_owns_name_and_type_diagnostics_and_does_not_ignore_contracts() {
    let scratch = tempfile::tempdir().unwrap();
    let rust = scratch.path().join("compat.rs");
    fs::write(
        &rust,
        "fn requires(payload: bool) -> bool { payload }\nfn main() { requires(true); }",
    )
    .unwrap();
    let _ = invoke(&["check"], &rust, None, true);

    let source = scratch.path().join("invalid.ptn");
    for (program, expected) in [
        ("fn main() -> i32 { missing }", "unknown binding `missing`"),
        (
            "fn f(x: i32) -> i32 { x }\nfn main() -> i32 { f(true) }",
            "expected i32, found bool",
        ),
        (
            "fn main() -> i32 { if true { 1 } else { false } }",
            "expected i32, found bool",
        ),
        (
            "fn f() requires: false, {}\nfn main() { f(); }",
            "contradictory `requires` clauses",
        ),
    ] {
        fs::write(&source, program).unwrap();
        let stderr = invoke(&["check"], &source, None, false);
        assert!(
            stderr.contains(expected) && stderr.contains("invalid.ptn:"),
            "{stderr}"
        );
        let output = scratch.path().join("invalid.o");
        let emitted = invoke(&["emit", "obj"], &source, Some(&output), false);
        assert_eq!(emitted, stderr);
        assert!(!output.exists());
    }
}

#[test]
fn local_initialization_and_mutability_are_checked_on_every_incoming_path() {
    let scratch = tempfile::tempdir().unwrap();
    let source = scratch.path().join("init.ptn");
    let output = scratch.path().join("init.mir");
    fs::write(
        &source,
        "fn select(flag: bool) -> i32 {
            let selected: i32;
            if flag { selected = 42; } else { selected = 7; };
            let mut value = selected;
            let saved = value;
            if flag { value = 7; } else { value = 42; };
            if value != saved { saved } else { 1 }
        }
        fn main() -> i32 {
            if select(false) == 7 { select(true) } else { 2 }
        }",
    )
    .unwrap();
    invoke(&["check"], &source, None, true);
    #[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
    {
        let exe = scratch.path().join("init");
        invoke(&["build"], &source, Some(&exe), true);
        assert_eq!(Command::new(exe).status().unwrap().code(), Some(42));
    }

    for (body, expected) in [
        (
            "if flag { x = 1; } else {}; x",
            "binding `x` may be uninitialized",
        ),
        (
            "if flag { x = 1; } else {}; x = 2; x",
            "cannot assign twice to immutable binding `x`",
        ),
        ("{ let x = 1; x; }; x", "binding `x` may be uninitialized"),
        ("x = x; x", "binding `x` may be uninitialized"),
    ] {
        fs::write(
            &source,
            format!("fn f(flag: bool) -> i32 {{ let x: i32; {body} }}"),
        )
        .unwrap();
        let err = invoke(&["check"], &source, None, false);
        assert!(
            err.contains(expected) && err.contains("init.ptn:1:"),
            "{err}"
        );
        assert_eq!(invoke(&["emit", "mir"], &source, Some(&output), false), err);
        assert!(!output.exists());
    }
}

#[test]
fn scalar_contracts_prove_calls_and_returns_before_emission() {
    let scratch = tempfile::tempdir().unwrap();
    let source = scratch.path().join("contracts.ptn");
    let output = scratch.path().join("contracts.o");
    let helpers = "fn guarded(x: i32) -> i32
        requires: x != 0,
        ensures: result != 0,
        { x }
        fn seed() -> n: i32 ensures: n == 42, { 42 }";
    let positive = format!(
        "fn main() -> i32 {{ checked(seed()) }}
        fn checked(x: i32) -> i32 ensures: result != 0, {{
            let mut y = x;
            if y == 0 {{ y = 42; }} else {{ guarded(y); }};
            guarded(y)
        }}
        {helpers}"
    );
    fs::write(&source, positive).unwrap();
    invoke(&["check"], &source, None, true);
    #[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
    {
        let exe = scratch.path().join("contracts");
        invoke(&["build"], &source, Some(&exe), true);
        assert_eq!(Command::new(exe).status().unwrap().code(), Some(42));
    }
    for (body, expected) in [
        (
            "fn main() -> i32 { guarded(0) }",
            "cannot prove `requires` of `guarded`",
        ),
        (
            "fn bad(x: i32) -> i32 ensures: result != 0, { if x != 0 { x } else { 0 } }",
            "cannot prove `ensures` of `bad`",
        ),
        (
            "fn bad(x: i32) -> i32 { let mut y = x; if y != 0 { y = 0; guarded(y) } else { 1 } }",
            "cannot prove `requires` of `guarded`",
        ),
        (
            "fn bad() -> i32 ensures: result == 42, { bad() }",
            "recursive contract summary",
        ),
        (
            "fn bad() -> i32 ensures: result == seed(), { 43 }",
            "cannot prove `ensures` of `bad`",
        ),
    ] {
        fs::write(&source, format!("{body}\n{helpers}")).unwrap();
        let diagnostic = invoke(&["check"], &source, None, false);
        assert!(
            diagnostic.contains(expected) && diagnostic.contains("contracts.ptn:1:"),
            "{diagnostic}"
        );
        assert_eq!(
            invoke(&["emit", "obj"], &source, Some(&output), false),
            diagnostic
        );
        assert!(!output.exists());
    }
}

#[test]
fn mixed_source_modules_resolve_and_check_in_one_compilation() {
    let scratch = tempfile::tempdir().unwrap();
    let dir = scratch.path();
    let root = dir.join("main.ptn");
    let rust = dir.join("bridge.rs");
    let native = dir.join("values.ptn");
    fs::create_dir(dir.join("bridge")).unwrap();
    fs::write(dir.join("bridge/nested.rs"), "pub fn value() -> i32 { 7 }").unwrap();
    fs::write(
        &root,
        "mod bridge; mod values; fn main() -> i32 { bridge::answer() }",
    )
    .unwrap();
    fs::write(
        &native,
        "pub fn value(x: i32) -> i32 requires: x == 42, ensures: result == 42, { x }",
    )
    .unwrap();
    let bridge = "mod nested; pub fn answer() -> i32 { if nested::value() == 7 { crate::values::value(42) } else { 1 } }";
    fs::write(&rust, bridge).unwrap();
    invoke(&["check"], &root, None, true);
    #[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
    {
        let exe = dir.join("mixed");
        invoke(&["build"], &root, Some(&exe), true);
        assert_eq!(Command::new(exe).status().unwrap().code(), Some(42));
    }
    let output = dir.join("mixed.o");
    for (text, message) in [
        (
            "pub fn answer() -> i32 { true }",
            "expected i32, found bool",
        ),
        (
            "pub fn answer() -> i32 { let n: i32; n }",
            "binding `n` may be uninitialized",
        ),
        (
            "pub fn answer() -> i32 { crate::values::value(0) }",
            "cannot prove `requires` of `values::value`",
        ),
        (
            "fn answer() -> i32 { 42 }",
            "function `bridge::answer` is private",
        ),
    ] {
        fs::write(&rust, text).unwrap();
        let diagnostic = invoke(&["emit", "obj"], &root, Some(&output), false);
        let file = if message.contains("private") {
            "main.ptn"
        } else {
            "bridge.rs"
        };
        assert!(
            diagnostic.contains(message) && diagnostic.contains(&format!("{file}:1:")),
            "{diagnostic}"
        );
        assert!(!output.exists());
    }
    fs::write(&rust, bridge).unwrap();
    let diagnostic = invoke(&["emit", "mir"], &root, Some(&rust), false);
    assert!(
        diagnostic.contains("output would overwrite the source file"),
        "{diagnostic}"
    );
    assert_eq!(fs::read_to_string(&rust).unwrap(), bridge);
    fs::write(dir.join("bridge.ptn"), "").unwrap();
    let diagnostic = invoke(&["check"], &root, None, false);
    assert!(
        diagnostic.contains("ambiguous module `bridge`") && diagnostic.contains("main.ptn:1:"),
        "{diagnostic}"
    );
}

#[test]
#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
fn float_contracts_use_verified_summaries_and_the_tested_value() {
    let scratch = tempfile::tempdir().unwrap();
    let source = scratch.path().join("float.ptn");
    let exe = scratch.path().join("float");
    let object = scratch.path().join("float.o");
    let divide = "fn divide(x: f32, y: f32) -> result: f32 requires: y != 0.0, { x / y }\n";
    let main = "fn main() -> i32 { if divide(4.0, get_some()) == 0.8 { 42 } else { 1 } }\n";
    let summary = "fn get_some() -> out: f32 ensures: out != 0, { 5.0 }\n";
    fs::write(&source, format!("{divide}{summary}{main}")).unwrap();
    invoke(&["build"], &source, Some(&exe), true);
    assert_eq!(Command::new(&exe).status().unwrap().code(), Some(42));

    let guarded = r#"
fn get_some() -> f32 { 0.0 / 0.0 }
fn get_positive() -> out: f32 ensures: out > 0, {
    let value = get_some();
    if value > 0.0 { value } else { 2.0 }
}
fn main() -> i32 { if divide(84.0, get_positive()) == 42.0 { 42 } else { 1 } }
"#;
    fs::write(&source, format!("{divide}{guarded}")).unwrap();
    invoke(&["build"], &source, Some(&exe), true);
    assert_eq!(Command::new(&exe).status().unwrap().code(), Some(42));

    for (program, expected) in [
        (
            format!("fn get_some() -> f32 {{ 5.0 }}\n{main}"),
            "cannot prove `requires` of `divide`",
        ),
        (
            format!("fn get_some() -> out: f32 ensures: out != 0, {{ -0.0 }}\n{main}"),
            "cannot prove `ensures` of `get_some`",
        ),
        (
            guarded.replace("{ value }", "{ get_some() }"),
            "cannot prove `ensures` of `get_positive`",
        ),
        (
            guarded.replace(
                "if value > 0.0 { value } else { 2.0 }",
                "if value <= 0.0 { 2.0 } else { value }",
            ),
            "cannot prove `ensures` of `get_positive`",
        ),
    ] {
        fs::write(&source, format!("{divide}{program}")).unwrap();
        let error = invoke(&["emit", "obj"], &source, Some(&object), false);
        assert!(
            error.contains(expected) && error.contains("float.ptn:"),
            "{error}"
        );
        assert!(!object.exists());
    }
}

#[test]
#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
fn scalar_match_proves_arm_facts_without_leaking_them() {
    let scratch = tempfile::tempdir().unwrap();
    let source = scratch.path().join("dispatch.ptn");
    let exe = scratch.path().join("dispatch");
    let object = scratch.path().join("dispatch.o");
    let program = r#"
fn exact(x: i32) -> i32 requires: x == -1, ensures: result == -1, { x }
fn nonzero(x: i32) -> i32 requires: x != 0, ensures: result != 0, { x }
fn dispatch(input: i32) -> output: i32 ensures: output != 0, {
    let mut value = input;
    match value {
        0 => 42,
        -1 => exact(value),
        _ => { value = value; nonzero(value) }
    }
}
fn relay(value: i32) -> i32 { nonzero(dispatch(value)) }
fn guarded(value: i32) -> i32 {
    match value == 0 { false => nonzero(value), true => 42 }
}
fn main() -> i32 {
    if relay(-1) == -1 {
        match relay(guarded(12)) == 12 { true => relay(0), false => 1 }
    } else { 2 }
}
"#;
    fs::write(&source, program).unwrap();
    invoke(&["build"], &source, Some(&exe), true);
    assert_eq!(Command::new(&exe).status().unwrap().code(), Some(42));

    for (from, to, expected) in [
        (
            "value = value",
            "value = 0",
            "cannot prove `requires` of `nonzero`",
        ),
        (
            "_ => { value = value; nonzero(value) }",
            "",
            "non-exhaustive match",
        ),
        ("-1 => exact(value)", "0 => 1", "duplicate match pattern"),
        (
            "-1 => exact(value)",
            "false => 1",
            "expected i32, found bool",
        ),
        (
            "-1 => exact(value)",
            "-1 => false",
            "expected i32, found bool",
        ),
    ] {
        fs::write(&source, program.replace(from, to)).unwrap();
        let error = invoke(&["emit", "obj"], &source, Some(&object), false);
        assert!(
            error.contains(expected) && error.contains("dispatch.ptn:"),
            "{error}"
        );
        assert!(!object.exists());
    }
}

#[test]
#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
fn module_constants_feed_native_code_and_modular_proofs() {
    let scratch = tempfile::tempdir().unwrap();
    let source = scratch.path().join("constants.ptn");
    let bridge = scratch.path().join("bridge.rs");
    let executable = scratch.path().join("constants");
    let object = scratch.path().join("constants.o");
    let program = r#"mod bridge;
fn threshold() -> f32 ensures: result == bridge::LIMIT, { bridge::LIMIT }
fn exact(value: f32) -> i32 requires: value == bridge::LIMIT, { 42 }
fn main() -> i32 { bridge::answer() }
pub const ENABLED: bool = true;
"#;
    let rust = r#"pub fn answer() -> i32 {
    match crate::ENABLED { true => crate::exact(crate::threshold()), false => 1 }
}
pub const LIMIT: f32 = 4.0f32;
fn runtime() -> f32 { 4.0f32 }
"#;
    fs::write(&source, program).unwrap();
    fs::write(&bridge, rust).unwrap();
    invoke(&["build"], &source, Some(&executable), true);
    assert_eq!(Command::new(&executable).status().unwrap().code(), Some(42));

    let unproved = program.replace("ensures: result == bridge::LIMIT,", "");
    fs::write(&source, unproved).unwrap();
    let error = invoke(&["emit", "obj"], &source, Some(&object), false);
    assert!(
        error.contains("bridge.rs:2:") && error.contains("cannot prove `requires` of `exact`"),
        "{error}"
    );
    assert!(!object.exists());

    fs::write(&source, program).unwrap();
    for (definition, expected) in [
        (
            "const LIMIT: f32 = 4.0f32;",
            "constant `bridge::LIMIT` is private",
        ),
        ("pub const LIMIT: f32 = true;", "expected f32, found bool"),
        (
            "pub const LIMIT: f32 = runtime();",
            "constant initializer must be a scalar literal",
        ),
        (
            "pub const LIMIT: f32 = 4.0f32; const LIMIT: f32 = 5.0f32;",
            "duplicate value item `LIMIT`",
        ),
    ] {
        fs::write(
            &bridge,
            rust.replace("pub const LIMIT: f32 = 4.0f32;", definition),
        )
        .unwrap();
        let error = invoke(&["emit", "obj"], &source, Some(&object), false);
        assert!(error.contains(expected), "{error}");
        assert!(!object.exists());
    }
}

#[test]
#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
fn c_exports_link_without_bypassing_contracts() {
    let scratch = tempfile::tempdir().unwrap();
    let source = scratch.path().join("exports.ptn");
    let bridge = scratch.path().join("bridge.rs");
    let caller = scratch.path().join("caller.c");
    let object = scratch.path().join("exports.o");
    let executable = scratch.path().join("caller");
    let program = r#"mod bridge;
fn nonzero(x: i32) -> i32 requires: x != 0, ensures: result != 0, { x }
#[unsafe(no_mangle)]
pub extern "C" fn patina_choose(selector: i32, value: i32) -> i32
ensures: result != 0,
{ if selector < 0 { if value == 0 { 42 } else { nonzero(value) } } else { -1 } }
"#;
    fs::write(&source, program).unwrap();
    fs::write(
        &bridge,
        "#[unsafe(no_mangle)]\nextern \"C\" fn patina_touch(x: i32) { let y = x; }\n",
    )
    .unwrap();
    fs::write(
        &caller,
        r#"#include <stdint.h>
extern int32_t patina_choose(int32_t, int32_t);
extern void patina_touch(int32_t);
int main(void) {
    patina_touch(257);
    return patina_choose(-1, -70001) == -70001 && patina_choose(-1, 0) == 42
        && patina_choose(1, 12) == -1 ? 42 : 1;
}
"#,
    )
    .unwrap();
    invoke(&["emit", "obj"], &source, Some(&object), true);
    let linked = Command::new("cc")
        .arg(&caller)
        .arg(&object)
        .arg("-o")
        .arg(&executable)
        .output()
        .unwrap();
    assert!(
        linked.status.success(),
        "{}",
        String::from_utf8_lossy(&linked.stderr)
    );
    assert_eq!(Command::new(&executable).status().unwrap().code(), Some(42));

    let previous = fs::read(&object).unwrap();
    for (from, to, expected) in [
        (
            "\nensures: result",
            "\nrequires: selector < 0, ensures: result",
            "C exports cannot have `requires` clauses",
        ),
        (
            "if value == 0 { 42 } else { nonzero(value) }",
            "nonzero(value)",
            "cannot prove `requires` of `nonzero` at this call",
        ),
        (
            "result != 0,\n{",
            "result == 42,\n{",
            "cannot prove `ensures`",
        ),
        ("extern \"C\"", "extern \"Rust\"", "unsupported ABI `Rust`"),
        (
            "selector: i32",
            "selector: bool",
            "C exports only support i32 parameters",
        ),
        (
            "fn patina_choose(",
            "fn main(",
            "reserved C export name `main`",
        ),
        (
            "#[unsafe(no_mangle)]\n",
            "",
            "requires `#[unsafe(no_mangle)]`",
        ),
    ] {
        assert_eq!(program.matches(from).count(), 1, "{from}");
        fs::write(&source, program.replacen(from, to, 1)).unwrap();
        let error = invoke(&["emit", "obj"], &source, Some(&object), false);
        assert!(
            error.contains(expected) && error.contains("exports.ptn:"),
            "{error}"
        );
        assert_eq!(fs::read(&object).unwrap(), previous);
    }
    fs::write(&source, program).unwrap();
    fs::write(
        &bridge,
        "#[unsafe(no_mangle)]\nextern \"C\" fn patina_choose() {}\n",
    )
    .unwrap();
    let error = invoke(&["check"], &source, None, false);
    assert!(
        error.contains("duplicate C export `patina_choose`") && error.contains("bridge.rs:2:"),
        "{error}"
    );
}

#[test]
#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
fn c_imports_require_unsafe_and_supply_no_proof_facts() {
    let scratch = tempfile::tempdir().unwrap();
    let source = scratch.path().join("main.ptn");
    let bridge = scratch.path().join("bridge.rs");
    let provider = scratch.path().join("provider.c");
    let object = scratch.path().join("main.o");
    let executable = scratch.path().join("mixed");
    let program = r#"mod bridge;
fn exact(value: i32) -> i32 requires: value == 42, { value }
fn main() -> i32 {
    let value = bridge::next();
    if value == 42 { exact(value) } else { 1 }
}
"#;
    let rust = r#"unsafe extern "C" {
    fn patina_test_set(value: i32);
    fn patina_test_next(value: i32) -> i32;
}
pub fn next() -> i32 { unsafe { patina_test_set(-70001); patina_test_next(-70001) } }
"#;
    fs::write(&source, program).unwrap();
    fs::write(&bridge, rust).unwrap();
    fs::write(
        &provider,
        r#"#include <stdint.h>
static int32_t saved;
void patina_test_set(int32_t value) { saved = value; }
int32_t patina_test_next(int32_t value) { return saved == -70001 && value == saved ? 42 : -1; }
"#,
    )
    .unwrap();
    invoke(&["emit", "obj"], &source, Some(&object), true);
    let linked = Command::new("cc")
        .arg(&provider)
        .arg(&object)
        .arg("-o")
        .arg(&executable)
        .output()
        .unwrap();
    assert!(
        linked.status.success(),
        "{}",
        String::from_utf8_lossy(&linked.stderr)
    );
    assert_eq!(Command::new(&executable).status().unwrap().code(), Some(42));

    let previous = fs::read(&object).unwrap();
    for (from, to, expected) in [
        (
            "unsafe { patina_test_set(-70001); patina_test_next(-70001) }",
            "unsafe { patina_test_set(-70001); }; patina_test_next(-70001)",
            "requires an `unsafe` block",
        ),
        (
            "patina_test_next(-70001) }",
            "patina_test_next(true) }",
            "expected i32, found bool",
        ),
        (
            "fn patina_test_next(value: i32) -> i32;",
            "fn patina_test_next(value: i32) -> i32 ensures: result == 42,;",
            "expected `;`",
        ),
    ] {
        assert_eq!(rust.matches(from).count(), 1);
        fs::write(&bridge, rust.replacen(from, to, 1)).unwrap();
        let error = invoke(&["emit", "obj"], &source, Some(&object), false);
        assert!(
            error.contains(expected) && error.contains("bridge.rs:"),
            "{error}"
        );
        assert_eq!(fs::read(&object).unwrap(), previous);
    }
    fs::write(&bridge, rust).unwrap();
    // Test the foreign result directly, rather than a Patina function with no summary.
    fs::write(
        &source,
        r#"unsafe extern "C" { fn patina_test_next(value: i32) -> i32; }
fn exact(value: i32) -> i32 requires: value == 42, { value }
fn main() -> i32 { unsafe { exact(patina_test_next(-70001)) } }
"#,
    )
    .unwrap();
    let error = invoke(&["emit", "obj"], &source, Some(&object), false);
    assert!(
        error.contains("cannot prove `requires` of `exact`") && error.contains("main.ptn:3:"),
        "{error}"
    );
    assert_eq!(fs::read(&object).unwrap(), previous);
}

#[test]
#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
fn pure_helpers_normalize_to_static_contracts() {
    let scratch = tempfile::tempdir().unwrap();
    let source = scratch.path().join("main.ptn");
    let bridge = scratch.path().join("bridge.rs");
    let executable = scratch.path().join("pure");
    let object = scratch.path().join("pure.o");
    let program = r#"mod bridge;
fn zero() -> i32 ensures: result == 0, { 0 }
fn wrap_zero() -> i32 ensures: result == 0, { zero() }
fn accept(x: i32) -> i32
requires: bridge::positive(x),
ensures: result != wrap_zero(),
{ x }
fn main() -> i32 { accept(42) }
"#;
    let rust = "pub fn positive(x: i32) -> bool { x > 0 }\n";
    fs::write(&source, program).unwrap();
    fs::write(&bridge, rust).unwrap();
    invoke(&["build"], &source, Some(&executable), true);
    assert_eq!(Command::new(&executable).status().unwrap().code(), Some(42));
    invoke(&["emit", "obj"], &source, Some(&object), true);
    let previous = fs::read(&object).unwrap();
    fs::write(&source, program.replace("accept(42)", "accept(0)")).unwrap();
    let error = invoke(&["emit", "obj"], &source, Some(&object), false);
    assert!(
        error.contains("cannot prove `requires` of `accept`") && error.contains("main.ptn:8:"),
        "{error}"
    );
    assert_eq!(fs::read(&object).unwrap(), previous);

    fs::write(&source, program).unwrap();
    for (bridge_body, expected) in [
        (
            "fn leaf(x: i32) -> bool { unsafe { x > 0 } }\nfn middle(x: i32) -> bool { leaf(x) }\npub fn positive(x: i32) -> bool { middle(x) }",
            "impure function `bridge::positive`",
        ),
        (
            "unsafe extern \"C\" { fn foreign(x: i32) -> i32; }\npub fn positive(x: i32) -> bool { unsafe { foreign(x) > 0 } }",
            "impure function `bridge::positive`",
        ),
        (
            "pub fn positive(x: i32) -> bool { positive(x) }",
            "recursive pure function",
        ),
        (
            "pub fn positive(x: bool) -> bool { x }",
            "expected bool, found i32",
        ),
    ] {
        fs::write(&bridge, bridge_body).unwrap();
        let error = invoke(&["emit", "obj"], &source, Some(&object), false);
        assert!(
            error.contains(expected) && error.contains("main.ptn:5:"),
            "{error}"
        );
        assert_eq!(fs::read(&object).unwrap(), previous);
    }

    let floats = r#"fn nonpositive(x: f32) -> bool { x <= 0.0 }
fn checked(x: f32) -> f32
ensures: nonpositive(result) == false,
{ if x <= 0.0 { 1.0 } else { x } }
"#;
    fs::write(&source, floats).unwrap();
    invoke(&["check"], &source, None, true);
    fs::write(
        &source,
        floats.replace("nonpositive(result) == false", "result > 0.0"),
    )
    .unwrap();
    let error = invoke(&["check"], &source, None, false);
    assert!(
        error.contains("cannot prove `ensures` of `checked`") && error.contains("main.ptn:3:"),
        "{error}"
    );
}

#[test]
fn early_returns_terminate_paths_without_bypassing_contracts() {
    let scratch = tempfile::tempdir().unwrap();
    let source = scratch.path().join("main.ptn");
    let bridge = scratch.path().join("bridge.rs");
    let program = r#"mod bridge;
fn exact(x: i32) -> i32 requires: x == 42, { x }
fn checked(x: i32) -> i32 ensures: result == 42, {
    let y: i32;
    if x == 42 { return x; } else { y = bridge::answer(x); };
    if y == 42 { y } else { 42 }
}
fn main() -> i32 { exact(checked(42)); exact(checked(0)) }
"#;
    let rust = r#"fn unit() { return; }
pub fn answer(x: i32) -> i32 {
    unit();
    if x == 1 { return 42; }
    match x { 0 => return 42, _ => 42 }
}
"#;
    fs::write(&source, program).unwrap();
    fs::write(&bridge, rust).unwrap();
    invoke(&["check"], &source, None, true);
    #[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
    {
        let exe = scratch.path().join("returns");
        invoke(&["build"], &source, Some(&exe), true);
        assert_eq!(Command::new(exe).status().unwrap().code(), Some(42));
    }

    let mir = scratch.path().join("returns.mir");
    invoke(&["emit", "mir"], &source, Some(&mir), true);
    let previous = fs::read(&mir).unwrap();
    for (input, message, location) in [
        (
            program.replace("return x;", "return 0;"),
            "cannot prove `ensures` of `checked`",
            "main.ptn:5:",
        ),
        (
            program.replace("return x;", "return true;"),
            "expected i32, found bool",
            "main.ptn:5:",
        ),
        (
            program.replace("return x;", "();"),
            "binding `y` may be uninitialized",
            "main.ptn:6:",
        ),
        (
            "fn missing(flag: bool) -> i32 { if flag { return 42; } }".into(),
            "expected i32, found ()",
            "main.ptn:1:",
        ),
    ] {
        fs::write(&source, input).unwrap();
        let error = invoke(&["emit", "mir"], &source, Some(&mir), false);
        assert!(
            error.contains(message) && error.contains(location),
            "{error}"
        );
        assert_eq!(fs::read(&mir).unwrap(), previous);
    }
}

#[test]
fn shared_local_borrows_preserve_scalar_facts_and_block_writes() {
    let scratch = tempfile::tempdir().unwrap();
    let source = scratch.path().join("main.ptn");
    let bridge = scratch.path().join("bridge.rs");
    fs::write(
        &source,
        "mod bridge; fn exact(x: i32) -> i32 requires: x == 42, { x } fn main() -> i32 { bridge::answer(42) }",
    )
    .unwrap();
    let rust = "pub fn answer(x: i32) -> i32 {
    let mut value = x;
    let result = {
        let view = &value;
        { let second = &value; *second; };
        if value == 42 { super::exact(*view) } else { return 1; }
    };
    value = 2;
    if value == 2 { result } else { 3 }
}";
    fs::write(&bridge, rust).unwrap();
    let mir = scratch.path().join("out.mir");
    invoke(&["emit", "mir"], &source, Some(&mir), true);
    let previous = fs::read(&mir).unwrap();
    #[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
    {
        let app = scratch.path().join("app");
        invoke(&["build"], &source, Some(&app), true);
        assert_eq!(Command::new(app).status().unwrap().code(), Some(42));
    }
    for (input, message, location) in [
        (
            rust.replace("        if value", "        value = 42;\n        if value"),
            "cannot assign to `value` while it is shared-borrowed",
            "bridge.rs:6:",
        ),
        (
            rust.replace("let mut value = x;", "let mut value: i32;"),
            "binding `value` may be uninitialized",
            "bridge.rs:4:",
        ),
        (
            rust.replace("super::exact(*view)", "return view"),
            "a local borrow can only be used through dereference",
            "bridge.rs:6:",
        ),
        (
            rust.replace("if value == 2 { result } else { 3 }", "super::exact(value)"),
            "cannot prove `requires` of `exact` at this call",
            "bridge.rs:9:",
        ),
    ] {
        fs::write(&bridge, input).unwrap();
        let error = invoke(&["emit", "mir"], &source, Some(&mir), false);
        assert!(
            error.contains(message) && error.contains(location),
            "{error}"
        );
        assert_eq!(fs::read(&mir).unwrap(), previous);
    }
}

#[test]
fn exclusive_local_borrows_check_access_and_replace_place_facts() {
    let scratch = tempfile::tempdir().unwrap();
    let source = scratch.path().join("main.ptn");
    let bridge = scratch.path().join("bridge.rs");
    fs::write(
        &source,
        "mod bridge;
fn exact(x: i32) -> i32 requires: x == 42, { x }
fn main() -> i32 { bridge::update(42) }",
    )
    .unwrap();
    let program = "pub fn update(input: i32) -> i32 {
    let mut x = input;
    if x != 42 { return 1; }
    let saved = {
        let view = &mut x;
        let old = *view;
        *view = 7;
        if *view != 7 { return 2; }
        super::exact(old)
    };
    if x == 7 { saved } else { 3 }
}";
    fs::write(&bridge, program).unwrap();
    let mir = scratch.path().join("out.mir");
    invoke(&["emit", "mir"], &source, Some(&mir), true);
    let previous = fs::read(&mir).unwrap();
    #[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
    {
        let app = scratch.path().join("app");
        invoke(&["build"], &source, Some(&app), true);
        assert_eq!(Command::new(app).status().unwrap().code(), Some(42));
    }
    for (before, after, diagnostic, line) in [
        (
            "let old = *view;",
            "let old = x;",
            "cannot read `x` while it is mutably borrowed",
            6,
        ),
        (
            "*view = 7;",
            "x = 7;",
            "cannot assign to `x` while it is mutably borrowed",
            7,
        ),
        (
            "let old = *view;",
            "let other = &x; let old = *view;",
            "cannot borrow `x` while it is mutably borrowed",
            6,
        ),
        (
            "let view = &mut x;",
            "let shared = &x; let view = &mut x;",
            "cannot mutably borrow `x` while it is shared-borrowed",
            5,
        ),
        (
            "let mut x = input;",
            "let x = input;",
            "cannot mutably borrow immutable binding `x`",
            5,
        ),
        (
            "let view = &mut x;",
            "let view = &x;",
            "cannot assign through shared borrow `view`",
            7,
        ),
        (
            "super::exact(old)",
            "super::exact(*view)",
            "cannot prove `requires` of `exact` at this call",
            9,
        ),
    ] {
        fs::write(&bridge, program.replace(before, after)).unwrap();
        let error = invoke(&["emit", "mir"], &source, Some(&mir), false);
        assert!(
            error.contains(diagnostic) && error.contains(&format!("bridge.rs:{line}:")),
            "{error}"
        );
        assert_eq!(fs::read(&mir).unwrap(), previous);
    }
}

#[test]
fn reborrows_suspend_the_parent_and_preserve_place_identity() {
    let scratch = tempfile::tempdir().unwrap();
    let source = scratch.path().join("main.ptn");
    let bridge = scratch.path().join("bridge.rs");
    fs::write(
        &source,
        "mod bridge;
fn exact(x: i32) -> i32 requires: x == 42, { x }
fn main() -> i32 { bridge::update(42) }",
    )
    .unwrap();
    let program = "pub fn update(input: i32) -> i32 {
    let mut x = input;
    if x != 42 { return 1; }
    let parent = &mut x;
    let before = *parent;
    {
        let child = &mut *parent;
        *child = 7;
        if *child != 7 { return 2; }
    };
    {
        let read = &*parent;
        if *read != 7 { return 3; }
    };
    *parent = 9;
    if *parent != 9 { return 4; }
    super::exact(before)
}";
    fs::write(&bridge, program).unwrap();
    let mir = scratch.path().join("out.mir");
    invoke(&["emit", "mir"], &source, Some(&mir), true);
    let previous = fs::read(&mir).unwrap();
    #[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
    {
        let app = scratch.path().join("app");
        invoke(&["build"], &source, Some(&app), true);
        assert_eq!(Command::new(app).status().unwrap().code(), Some(42));
    }
    for (before, after, diagnostic, location) in [
        (
            "*child = 7;",
            "*parent = 7;",
            "cannot access `x` through a suspended loan",
            "bridge.rs:8:",
        ),
        (
            "if *read != 7",
            "if *parent != 7",
            "cannot access `x` through a suspended loan",
            "bridge.rs:13:",
        ),
        (
            "if *read != 7",
            "if x != 7",
            "cannot read `x` while it is mutably borrowed",
            "bridge.rs:13:",
        ),
        (
            "*child = 7;",
            "let other = &*parent; *child = 7;",
            "cannot reborrow `x` through a suspended loan",
            "bridge.rs:8:",
        ),
        (
            "let parent = &mut x;",
            "let parent = &x;",
            "reborrow requires a mutable parent loan",
            "bridge.rs:7:",
        ),
        (
            "super::exact(before)",
            "super::exact(*parent)",
            "cannot prove `requires` of `exact` at this call",
            "bridge.rs:17:",
        ),
    ] {
        fs::write(&bridge, program.replace(before, after)).unwrap();
        let error = invoke(&["emit", "mir"], &source, Some(&mir), false);
        assert!(
            error.contains(diagnostic) && error.contains(location),
            "{error}"
        );
        assert_eq!(fs::read(&mir).unwrap(), previous);
    }
}

#[test]
fn pure_relational_predicates_reuse_facts_for_the_same_values() {
    let scratch = tempfile::tempdir().unwrap();
    let source = scratch.path().join("main.ptn");
    let helper = scratch.path().join("helper.rs");
    fs::write(
        &helper,
        "pub fn below(x: i32, y: i32) -> bool { x < y }
pub fn same(x: i32, y: i32) -> bool { x == y }",
    )
    .unwrap();
    let program = "mod helper;
fn checked(x: i32, y: i32) -> i32 requires: helper::below(x, y), { 42 }
fn equal(x: i32, y: i32) requires: helper::same(x, y), {}
fn route(input: i32, limit: i32) -> i32 {
    let mut x = input;
    equal(x, x);
    if helper::below(x, limit) { checked(x, limit) } else { 1 }
}
fn main() -> i32 { checked(3, 5); route(3, 5) }";
    fs::write(&source, program).unwrap();
    let mir = scratch.path().join("out.mir");
    invoke(&["emit", "mir"], &source, Some(&mir), true);
    let previous = fs::read(&mir).unwrap();
    #[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
    {
        let app = scratch.path().join("app");
        invoke(&["build"], &source, Some(&app), true);
        assert_eq!(Command::new(app).status().unwrap().code(), Some(42));
    }
    for changed in [
        program.replace("{ checked(x, limit) }", "{ x = 99; checked(x, limit) }"),
        program.replace("{ checked(x, limit) }", "{ checked(limit, x) }"),
        program.replace("checked(3, 5);", "checked(5, 3);"),
        program.replace(
            "if helper::below(x, limit) { checked(x, limit) } else { 1 }",
            "checked(x, limit)",
        ),
    ] {
        fs::write(&source, changed).unwrap();
        let error = invoke(&["emit", "mir"], &source, Some(&mir), false);
        assert!(
            error.contains("cannot prove `requires` of `checked` at this call"),
            "{error}"
        );
        assert_eq!(fs::read(&mir).unwrap(), previous);
    }
}

#[test]
fn lazy_boolean_branches_preserve_only_reaching_contract_facts() {
    let scratch = tempfile::tempdir().unwrap();
    let source = scratch.path().join("main.ptn");
    let bridge = scratch.path().join("bridge.rs");
    fs::write(
        &source,
        "mod bridge;
fn admits(x: i32) -> bool requires: x > 0, { true }
fn positive(x: i32) -> i32 requires: x > 0, { 42 }
fn main() -> i32 {
    if bridge::route(0) != 7 { return 1; }
    if bridge::choose(0) != 8 { return 2; }
    if bridge::skip() == false { return 3; }
    bridge::route(1)
}",
    )
    .unwrap();
    let program = "pub fn route(x: i32) -> i32 {
    if x > 0 && super::admits(x) { super::positive(x) } else { 7 }
}
pub fn choose(x: i32) -> i32 {
    if x <= 0 || super::admits(x) { 8 } else { super::positive(x) }
}
pub fn skip() -> bool { true || false && (return false) }
";
    fs::write(&bridge, program).unwrap();
    let mir = scratch.path().join("out.mir");
    invoke(&["emit", "mir"], &source, Some(&mir), true);
    let previous = fs::read(&mir).unwrap();
    #[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
    {
        let app = scratch.path().join("app");
        invoke(&["build"], &source, Some(&app), true);
        assert_eq!(Command::new(app).status().unwrap().code(), Some(42));
    }
    for (before, after, diagnostic, location) in [
        (
            "x > 0 &&",
            "x >= 0 &&",
            "cannot prove `requires` of `admits`",
            "bridge.rs:2:",
        ),
        (
            "|| super::admits(x) { 8 } else { super::positive(x) }",
            "|| super::admits(x) { super::positive(x) } else { 8 }",
            "cannot prove `requires` of `positive`",
            "bridge.rs:5:",
        ),
        (
            "true || false",
            "true || 0",
            "expected bool, found i32",
            "bridge.rs:7:",
        ),
    ] {
        let changed = program.replace(before, after);
        assert_ne!(program, changed);
        fs::write(&bridge, changed).unwrap();
        let error = invoke(&["emit", "mir"], &source, Some(&mir), false);
        assert!(
            error.contains(diagnostic) && error.contains(location),
            "{error}"
        );
        assert_eq!(fs::read(&mir).unwrap(), previous);
    }
}

#[test]
fn signed_division_proves_nonzero_and_no_overflow_before_emission() {
    let scratch = tempfile::tempdir().unwrap();
    let source = scratch.path().join("main.ptn");
    let bridge = scratch.path().join("bridge.rs");
    let program = "mod bridge;
fn quotient(n: i32, d: i32) -> i32 requires: d != 0, d != -1, { n / d }
fn exact() -> i32 ensures: result == -42, { -85 / 2 }
fn main() -> i32 {
    if quotient(-85, 2) != -42 { return 1; }
    if bridge::divide(-2147483648, -1) != 7 { return 2; }
    if bridge::divide(85, 0) != 7 { return 3; }
    if bridge::divide(85, -2) != -42 { return 4; }
    if exact() == -42 { 42 } else { 5 }
}";
    let rust = "pub fn divide(n: i32, d: i32) -> i32 {
    if d == 0 || d == -1 { return 7; }
    n / d
}";
    fs::write(&source, program).unwrap();
    fs::write(&bridge, rust).unwrap();
    let mir = scratch.path().join("out.mir");
    invoke(&["emit", "mir"], &source, Some(&mir), true);
    let previous = fs::read(&mir).unwrap();
    #[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
    {
        let app = scratch.path().join("app");
        invoke(&["build"], &source, Some(&app), true);
        assert_eq!(Command::new(app).status().unwrap().code(), Some(42));
    }
    for (input, message, location) in [
        (
            program.replace("d != 0, d != -1,", "d != 0,"),
            "cannot prove `i32` division will not overflow",
            "main.ptn:2:",
        ),
        (
            "fn bare() -> i32 { 4 / 0 }".into(),
            "cannot prove `i32` divisor is nonzero",
            "main.ptn:1:",
        ),
        (
            "fn bare() -> i32 { -2147483648 / -1 }".into(),
            "cannot prove `i32` division will not overflow",
            "main.ptn:1:",
        ),
    ] {
        fs::write(&source, input).unwrap();
        let error = invoke(&["emit", "mir"], &source, Some(&mir), false);
        assert!(
            error.contains(message) && error.contains(location),
            "{error}"
        );
        assert_eq!(fs::read(&mir).unwrap(), previous);
    }
}

#[test]
fn boolean_contract_clauses_support_and_or_and_not() {
    let scratch = tempfile::tempdir().unwrap();
    let source = scratch.path().join("boolean.ptn");
    fs::write(
        &source,
        "fn both(x: i32, y: i32) -> i32\nrequires: x > 0 && y > 0,\nensures: result >= 0 || !false,\n{ x }\nfn main() -> i32 { both(1, 2) }",
    )
    .unwrap();
    invoke(&["check"], &source, None, true);

    fs::write(
        &source,
        "fn divide(n: i32, d: i32) -> i32 requires: d != 0 && d != -1, { n / d }\nfn main() -> i32 { divide(1, 0) }",
    )
    .unwrap();
    let output = scratch.path().join("boolean.mir");
    let error = invoke(&["emit", "mir"], &source, Some(&output), false);
    assert!(
        error.contains("cannot prove `requires` of `divide`"),
        "{error}"
    );
}

fn invoke(
    args: &[&str],
    source: &std::path::Path,
    output: Option<&std::path::Path>,
    success: bool,
) -> String {
    let mut compiler = Command::new(env!("CARGO_BIN_EXE_patinac"));
    compiler.args(args).arg(source);
    if let Some(output) = output {
        compiler.arg("-o").arg(output);
    }
    if args[0] != "build" {
        compiler.env("PATH", source.parent().unwrap());
    }
    let result = compiler.output().unwrap();
    let stderr = String::from_utf8_lossy(&result.stderr).into_owned();
    assert_eq!(result.status.success(), success, "{args:?}: {stderr}");
    stderr
}
