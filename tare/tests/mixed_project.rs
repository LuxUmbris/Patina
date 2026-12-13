#![cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]

use std::{fs, process::Command};

#[test]
fn tare_builds_mixed_sources_without_cargo_staging() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    let src = root.join("src");
    fs::create_dir(&src).unwrap();
    let manifest = root.join("Tare.toml");
    let config =
        "[package]\nname = 'mixed'\nversion = '0.1.0'\n\n[[bin]]\npath = 'src/entry.ptn'\n";
    fs::write(&manifest, config).unwrap();
    fs::write(
        src.join("entry.ptn"),
        "mod bridge; fn main() -> i32 { bridge::answer() }",
    )
    .unwrap();
    let bridge = src.join("bridge.rs");
    fs::write(&bridge, "pub fn answer() -> i32 { 42 }").unwrap();
    let tare = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_tare"))
            .current_dir(&src)
            .env("CARGO", root.join("not-cargo"))
            .args(args)
            .output()
            .unwrap()
    };
    let result = tare(&["check"]);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let target = root.join("target/tare-native/mixed");
    assert!(!root.join("target").exists());
    let result = tare(&["build", "--manifest-path=../Tare.toml"]);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(Command::new(&target).status().unwrap().code(), Some(42));
    assert!(!root.join("target/tare/project").exists());
    let previous = fs::read(&target).unwrap();

    fs::write(&bridge, "pub fn answer() -> i32 { true }").unwrap();
    let result = tare(&["build"]);
    assert_eq!(result.status.code(), Some(1));
    let error = String::from_utf8_lossy(&result.stderr);
    assert!(
        error.contains("bridge.rs:1:") && error.contains("expected i32, found bool"),
        "{error}"
    );
    assert_eq!(fs::read(&target).unwrap(), previous);

    fs::write(
        &manifest,
        format!("{config}\n[dependencies]\nleaf = {{ path = '../leaf' }}\n"),
    )
    .unwrap();
    let result = tare(&["check"]);
    assert_eq!(result.status.code(), Some(1));
    let error = String::from_utf8_lossy(&result.stderr);
    assert!(
        error.contains("Tare.toml") && error.contains("unsupported manifest key `dependencies`"),
        "{error}"
    );
}
