use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

fn write(root: &Path, path: &str, content: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

fn tare(cwd: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_tare"))
        .current_dir(cwd)
        .env_remove("CARGO_TARGET_DIR")
        .env_remove("CARGO_BUILD_TARGET_DIR")
        .env("CARGO_TERM_COLOR", "never")
        .args(args)
        .output()
        .unwrap()
}

fn success(output: Output) -> Output {
    assert!(
        output.status.success(),
        "{}\n{}\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

#[test]
fn runs_from_nested_directory_with_rust_path_dependency() {
    let sandbox = tempfile::tempdir().unwrap();
    let root = sandbox.path();
    write(
        root,
        "app/Tare.toml",
        r#"
[package]
name = "tare_app"
version = "0.1.0"

[rust_dependencies]
my_rust = { package = "rust_fixture", path = "../rust dep", features = ["fixture"] }
"#,
    );
    write(
        root,
        "rust dep/Cargo.toml",
        "[package]\nname = 'rust_fixture'\nversion = '0.1.0'\n[features]\nfixture = []\n",
    );
    write(
        root,
        "rust dep/src/lib.rs",
        "#[cfg(feature = \"fixture\")] pub fn read() -> u32 { 42 }",
    );
    write(
        root,
        "app/src/main.rs",
        r#"fn main() {
    println!("{}:{}", my_rust::read(), std::env::args().nth(1).unwrap());
}"#,
    );
    // Tare must not allow Cargo to auto-discover a project-root build script.
    write(
        root,
        "app/build.rs",
        "compile_error!(\"not a Tare input\");",
    );
    let output = success(tare(
        &root.join("app/src"),
        &["run", "--offline", "--", "--manifest-path"],
    ));
    assert_eq!(output.stdout, b"42:--manifest-path\n");
    assert!(!root.join("app/Cargo.toml").exists());
}

#[test]
fn builds_and_tests_lowered_sources_with_transitive_tare_and_rust_dependencies() {
    let sandbox = tempfile::tempdir().unwrap();
    let root = sandbox.path();
    write(
        root,
        "app/Tare.toml",
        r#"
[package]
name = "native_app"
version = "0.1.0"

[[bin]]
name = "native_app"
path = "src/entry.ptn"

[dependencies]
middle = { package = "fixture_middle", path = "../middle", features = ["chosen"] }
"#,
    );
    write(
        root,
        "app/src/entry.ptn",
        r#"
mod message;
fn main() { print!("{}:{}", message::label(), middle::value()); }
"#,
    );
    write(
        root,
        "app/src/message.rs",
        r#"
pub fn label() -> result: &'static str { include_str!("label.txt") }
"#,
    );
    write(root, "app/src/label.txt", "tare");
    write(
        root,
        "app/tests/native.ptn",
        r#"
#[test]
fn native_dependency_is_linked() { assert_eq!(middle::value(), 42); }
"#,
    );
    write(
        root,
        "middle/Tare.toml",
        r#"
[package]
name = "fixture_middle"
version = "0.1.0"

[features]
chosen = []

[dependencies]
leaf = { path = "../leaf" }
"#,
    );
    write(
        root,
        "middle/src/lib.patina",
        r#"
#[cfg(feature = "chosen")]
pub fn value() -> result: u32 { leaf::base() + 2 }
"#,
    );
    write(
        root,
        "leaf/Tare.toml",
        r#"
[package]
name = "leaf"
version = "0.1.0"

[rust_dependencies]
rust_leaf = { path = "../rust_leaf" }
"#,
    );
    write(
        root,
        "leaf/src/lib.rs",
        "pub fn base() -> u32 { rust_leaf::number() }",
    );
    write(
        root,
        "rust_leaf/Cargo.toml",
        "[package]\nname = 'rust_leaf'\nversion = '0.1.0'\n",
    );
    write(
        root,
        "rust_leaf/src/lib.rs",
        "pub fn number() -> u32 { 40 }",
    );

    let manifest = "--manifest-path=app/Tare.toml";
    success(tare(root, &["check", "--offline", manifest]));
    success(tare(root, &["build", "--locked", "--offline", manifest]));
    let test = success(tare(
        root,
        &[
            "test",
            "--offline",
            manifest,
            "--",
            "--exact",
            "native_dependency_is_linked",
        ],
    ));
    let stdout = String::from_utf8_lossy(&test.stdout);
    assert!(
        stdout.contains("test native_dependency_is_linked ... ok"),
        "{stdout}"
    );
    assert!(
        stdout.contains("test result: ok. 1 passed; 0 failed; 0 ignored;"),
        "{stdout}"
    );
    let run = success(tare(root, &["run", "--offline", manifest]));
    assert_eq!(run.stdout, b"tare:42");
}

#[test]
fn reuses_unchanged_cargo_artifacts_and_removes_deleted_staged_modules() {
    let sandbox = tempfile::tempdir().unwrap();
    let root = sandbox.path();
    write(
        root,
        "app/Tare.toml",
        "[package]\nname='cache_app'\n[dependencies]\ncache_dep={path='../dep'}\n",
    );
    write(
        root,
        "app/src/main.rs",
        "mod inner; fn main() { println!(\"{}\", inner::value()); }",
    );
    write(
        root,
        "app/src/inner.rs",
        "pub fn value() -> u32 { cache_dep::value() }",
    );
    write(root, "dep/Tare.toml", "[package]\nname='cache_dep'\n");
    write(root, "dep/src/lib.rs", "pub fn value() -> u32 { 17 }");

    let app = root.join("app");
    let build = || {
        let output = success(tare(&app, &["build", "--offline", "--message-format=json"]));
        let artifacts: std::collections::BTreeMap<_, _> = String::from_utf8(output.stdout)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
            .filter(|value| value["reason"] == "compiler-artifact")
            .map(|value| {
                (
                    value["target"]["name"].as_str().unwrap().to_owned(),
                    value["fresh"].as_bool().unwrap(),
                )
            })
            .collect();
        assert_eq!(artifacts.len(), 2);
        (artifacts["cache_app"], artifacts["cache_dep"])
    };
    assert_eq!(build(), (false, false));
    assert_eq!(build(), (true, true));
    write(
        root,
        "app/src/inner.rs",
        "pub fn value() -> u32 { cache_dep::value() + 1 }",
    );
    assert_eq!(build(), (false, true));
    let run = success(tare(&app, &["run", "--offline"]));
    assert_eq!(run.stdout, b"18\n");

    fs::remove_file(app.join("src/inner.rs")).unwrap();
    let failure = tare(&app, &["check", "--offline"]);
    assert_eq!(failure.status.code(), Some(101));
    let stderr = String::from_utf8_lossy(&failure.stderr);
    assert!(
        stderr.contains("file not found for module `inner`"),
        "{stderr}"
    );
}

#[test]
fn rejects_native_cycles_nonlocal_specs_duplicate_aliases_and_source_collisions() {
    let sandbox = tempfile::tempdir().unwrap();
    let root = sandbox.path();
    let rejected = |diagnostic: &str| {
        let output = tare(root, &["check", "--offline"]);
        assert_eq!(output.status.code(), Some(1));
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains(diagnostic),
            "missing {diagnostic:?}: {stderr}"
        );
    };
    write(
        root,
        "Tare.toml",
        "[package]\nname='a'\n[dependencies]\nb={path='b'}\n",
    );
    write(
        root,
        "b/Tare.toml",
        "[package]\nname='b'\n[dependencies]\na={path='..'}\n",
    );
    rejected("Tare dependency cycle");
    write(
        root,
        "Tare.toml",
        "[package]\nname='a'\n[dependencies]\nb='1'\n",
    );
    rejected("dependency `b` must use a local path");
    write(
        root,
        "Tare.toml",
        "[package]\nname='a'\n[dependencies]\nb={path='b'}\n[rust_dependencies]\nb='1'\n",
    );
    rejected("dependency `b` appears in both [dependencies] and [rust_dependencies]");
    write(root, "Tare.toml", "[package]\nname='a'\n");
    write(root, "src/lib.rs", "");
    write(root, "src/lib.patina", "");
    rejected("multiple sources produce");
}

#[test]
fn refuses_to_overwrite_an_unowned_staging_directory() {
    let sandbox = tempfile::tempdir().unwrap();
    let root = sandbox.path();
    write(root, "Tare.toml", "[package]\nname='cache_owner'\n");
    write(root, "src/lib.rs", "");
    let unrelated = "target/tare/project/src/keep.rs";
    write(root, unrelated, "not generated by Tare");

    let output = tare(root, &["check", "--offline"]);
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("not owned by Tare"), "{stderr}");
    assert_eq!(
        fs::read_to_string(root.join(unrelated)).unwrap(),
        "not generated by Tare"
    );
}

#[test]
fn reports_frontend_failure_and_passes_through_run_exit_status() {
    let sandbox = tempfile::tempdir().unwrap();
    let root = sandbox.path();
    write(root, "Tare.toml", "[package]\nname='exit_status'\n");
    write(root, "src/main.patina", "fn main( {");
    let failure = tare(root, &["build", "--offline"]);
    assert_eq!(failure.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&failure.stderr);
    assert!(
        stderr.contains("could not lower") && stderr.contains("main.patina"),
        "{stderr}"
    );
    write(
        root,
        "src/main.patina",
        "fn main() { std::process::exit(23); }",
    );
    let run = tare(root, &["run", "--offline"]);
    assert_eq!(
        run.status.code(),
        Some(23),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
}
