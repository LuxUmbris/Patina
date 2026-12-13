use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

fn patinac(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_patinac"))
        .args(args)
        .output()
        .unwrap()
}

fn path(path: &Path) -> &str {
    path.to_str().unwrap()
}

#[test]
fn cli_checks_borrows_and_emits_rust_ir_and_linked_code() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let source = dir.join("main.patina");
    fs::write(
        &source,
        r#"
pub newtype UserId<T = u64> = T;
fn above_zero(x: f32) -> bool { x > 0.0 }
fn positive(x: f32) -> bool { above_zero(x) }
fn divide(x: f32, y: f32) -> result: f32
requires: positive(y),
ensures: result > 0.0,
{
    if x == 40.0 { return x / y; }
    x / y
}
fn main() {
    let arg = std::env::args().nth(1);
    let id = UserId::new(4_u64);
    assert_eq!(*id.as_inner(), 4);
    let permit = arg.as_deref() != Some("ensure");
    ensure: permit;
    let divisor = if arg.as_deref() == Some("zero") { 0.0 } else { 10.0 };
    let numerator = if arg.as_deref() == Some("negative") { -40.0 } else { 40.0 };
    println!("{}:{}", id.into_inner(), divide(numerator, divisor));
}
"#,
    )
    .unwrap();
    let executable = dir.join(format!("example{}", std::env::consts::EXE_SUFFIX));
    let result = patinac(&["build", path(&source), "-o", path(&executable)]);
    assert!(
        result.status.success() && executable.is_file(),
        "build: {result:?}"
    );
    let ok = Command::new(&executable).output().unwrap();
    assert!(ok.status.success(), "run: {ok:?}");
    assert_eq!(String::from_utf8_lossy(&ok.stdout).trim(), "4:4");
    for (arg, message) in [
        ("zero", "precondition failed"),
        ("negative", "postcondition failed"),
        ("ensure", "ensure condition failed"),
    ] {
        let failure = Command::new(&executable).arg(arg).output().unwrap();
        assert!(!failure.status.success());
        assert!(
            String::from_utf8_lossy(&failure.stderr).contains(message),
            "{failure:?}"
        );
    }
    for (mode, needle) in [
        ("hir", "fn divide"),
        ("thir", "temp_scope_id:"),
        ("mir", "bb0:"),
        ("llvm-ir", "target triple"),
    ] {
        let output = dir.join(mode);
        let result = patinac(&["emit", mode, path(&source), "-o", path(&output)]);
        assert!(result.status.success(), "{mode}: {result:?}");
        assert!(
            fs::read_to_string(output).unwrap().contains(needle),
            "{mode}"
        );
    }
    fs::write(
        &source,
        "newtype Marker = u8;\nfn main() { let s = String::new(); let r = &s; drop(s); println!(\"{r}\"); }\n",
    )
    .unwrap();
    let result = patinac(&["check", path(&source)]);
    assert!(!result.status.success());
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(
        stderr.contains("E0505") && stderr.contains("main.patina:2:") && stderr.contains("drop(s)"),
        "{stderr}"
    );
}

#[test]
fn rejects_impure_helpers_transitively_and_checks_try_exits() {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("probe.patina");
    fs::write(&source, "fn noisy() -> bool { println!(\"effect\"); true }\nfn relay() -> bool { noisy() }\nfn main() { ensure: relay(); }\n").unwrap();
    let fail = patinac(&["check", path(&source)]);
    let stderr = String::from_utf8_lossy(&fail.stderr);
    assert!(
        !fail.status.success()
            && stderr.contains("`relay` is not proven pure")
            && stderr.contains("probe.patina:3:"),
        "{fail:?}"
    );

    fs::write(
        &source,
        r#"
fn checked(x: Option<u32>) -> out: Option<u32>
ensures: false,
{ Some(x? + 1) }
fn main() { let _ = checked(None); }
"#,
    )
    .unwrap();
    let executable = tmp
        .path()
        .join(format!("try_exit{}", std::env::consts::EXE_SUFFIX));
    let built = patinac(&[
        "build",
        path(&source),
        "--edition",
        "2015",
        "-o",
        path(&executable),
    ]);
    assert!(built.status.success() && executable.is_file(), "{built:?}");
    let failure = Command::new(executable).output().unwrap();
    assert!(
        !failure.status.success()
            && String::from_utf8_lossy(&failure.stderr).contains("postcondition failed"),
        "{failure:?}"
    );
}

#[test]
fn predicate_helpers_cannot_disguise_nonprimitive_signatures() {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("purity.patina");
    let direct = r#"
#![allow(non_camel_case_types)]
struct u32;
impl PartialEq for u32 {
    fn eq(&self, _: &Self) -> bool { println!("effect"); true }
}
fn compare(a: u32, b: u32) -> bool { a == b }
fn main() { ensure: compare(u32, u32); }
"#;
    let transitive = r#"
#![allow(non_camel_case_types)]
type u32 = u64;
fn leaf() -> u32 { 4 }
fn relay() -> bool { leaf() == 4 }
fn main() { ensure: relay(); }
"#;
    for (fixture, call) in [(direct, "compare(u32, u32)"), (transitive, "relay()")] {
        fs::write(&source, fixture).unwrap();
        let checked = patinac(&["check", path(&source)]);
        let stderr = String::from_utf8_lossy(&checked.stderr);
        assert!(
            !checked.status.success()
                && stderr.contains("E0308")
                && stderr.contains("purity.patina:")
                && stderr.contains(&format!("ensure: {call}")),
            "{call}: {checked:?}"
        );
    }

    let valid = transitive
        .replace(
            "type u32 = u64;",
            "extern crate core as real_core;\nmod core {}\ntype u32 = real_core::primitive::u32;",
        )
        .replace("ensure: relay();", "ensure: relay(); println!(\"ok\");");
    fs::write(&source, valid).unwrap();
    let executable = tmp
        .path()
        .join(format!("purity{}", std::env::consts::EXE_SUFFIX));
    let built = patinac(&[
        "build",
        path(&source),
        "--edition",
        "2015",
        "-o",
        path(&executable),
    ]);
    assert!(built.status.success() && executable.is_file(), "{built:?}");
    let run = Command::new(executable).output().unwrap();
    assert!(run.status.success(), "{run:?}");
    assert_eq!(String::from_utf8_lossy(&run.stdout).trim(), "ok");
}

#[test]
fn predicate_operators_reject_overloads_and_keep_scalar_evaluation() {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("operators.ptn");
    let overloaded = r#"
struct Noisy;
impl PartialEq for Noisy {
    fn eq(&self, _: &Self) -> bool { println!("equality effect"); true }
}
impl std::ops::Not for Noisy {
    type Output = bool;
    fn not(self) -> bool { println!("unary effect"); true }
}
impl std::ops::Add for Noisy {
    type Output = u32;
    fn add(self, _: Self) -> u32 { println!("arithmetic effect"); 4 }
}
"#;
    for (body, clause) in [
        (
            "fn main() { let n = Noisy; ensure: n == n; }",
            "ensure: n == n",
        ),
        ("fn main()\nrequires: !Noisy,\n{}", "requires: !Noisy"),
        (
            "fn main()\nensures: Noisy + Noisy == 4,\n{}",
            "ensures: Noisy + Noisy == 4",
        ),
    ] {
        fs::write(&source, format!("{overloaded}{body}\n")).unwrap();
        let checked = patinac(&["check", path(&source)]);
        let stderr = String::from_utf8_lossy(&checked.stderr);
        assert!(
            !checked.status.success()
                && (stderr.contains("predicate operators require primitive scalar operands")
                    || (clause == "requires: !Noisy" && stderr.contains("E0308")))
                && stderr.contains("operators.ptn:")
                && stderr.contains(clause),
            "{clause}: {checked:?}"
        );
    }

    fs::write(
        &source,
        r#"
fn may_panic(n: u32) -> bool { 1 / n > 0 }
const fn bump(n: i32) -> i32
requires: n + 1 == 5,
{ n + 1 }
fn main() {
    const VALUE: i32 = bump(4);
    let __patina_scalar = VALUE;
    let n: i32 = 4;
    ensure: -n * -(n - 2) == 8 && -128i8 == i8::MIN && (true || may_panic(0));
    ensure: __patina_scalar == 5 && !(false && may_panic(0));
    println!("ok");
}
"#,
    )
    .unwrap();
    let executable = tmp
        .path()
        .join(format!("operators{}", std::env::consts::EXE_SUFFIX));
    let built = patinac(&["build", path(&source), "-o", path(&executable)]);
    assert!(built.status.success() && executable.is_file(), "{built:?}");
    let run = Command::new(executable).output().unwrap();
    assert!(run.status.success(), "{run:?}");
    assert_eq!(String::from_utf8_lossy(&run.stdout).trim(), "ok");
}

#[test]
fn rust_input_uses_patina_frontend_and_preserves_valid_rust() {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("rust_input.rs");
    let text = "fn ensure(n: u32) -> u32 { n + 1 }\nfn main() { assert_eq!(ensure(41), 42); }\n";
    fs::write(&source, text).unwrap();
    let checked = patinac(&["check", path(&source)]);
    assert!(checked.status.success(), "{checked:?}");
    let emitted = patinac(&["emit", "rust", path(&source)]);
    assert!(emitted.status.success(), "{emitted:?}");
    assert_eq!(emitted.stdout, text.as_bytes());

    fs::write(&source, "fn main() { ensure: 2 + 2 == 4; }").unwrap();
    let exe = tmp
        .path()
        .join(format!("rust_input{}", std::env::consts::EXE_SUFFIX));
    let built = patinac(&["build", path(&source), "-o", path(&exe)]);
    assert!(built.status.success() && exe.is_file(), "{built:?}");
    assert!(Command::new(exe).status().unwrap().success());

    fs::write(&source, "fn main() { let x =").unwrap();
    let emitted = patinac(&["emit", "rust", path(&source)]);
    let stderr = String::from_utf8_lossy(&emitted.stderr);
    assert!(
        !emitted.status.success() && emitted.stdout.is_empty(),
        "{emitted:?}"
    );
    assert!(
        stderr.contains("rust_input.rs:1:") && stderr.contains("let x ="),
        "{stderr}"
    );
}
