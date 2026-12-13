# Bootstrap

The active compiler is implemented in Rust as a host bootstrap, not as a frontend for `rustc`. Cargo builds the compiler itself. `patinac` compiles supported user programs directly from its own typed representation via Inkwell; it does not generate Rust, invoke Cargo, or invoke rustc. See [the top-level README](../README.md) for the active build.

## Historical archive

`stage0-rust-source.tar.gz` is a frozen snapshot of the earlier Rust-based toolchain, including its lockfile and tests. It contains no prebuilt binaries. That compiler transpiles `.ptn` to Rust, relies on rustc for language semantics, and inserts runtime assertions for contracts. It is useful for regression archaeology only; the active build never extracts or calls it.

To inspect and test the archive separately, use a fresh directory, a Rust nightly, and LLVM 23.1.6 development libraries (`LLVM_SYS_231_PREFIX`). From the repository root:

```sh
archive_dir=$(mktemp -d)
tar -xzf bootstrap/stage0-rust-source.tar.gz -C "$archive_dir"
cargo test --locked --workspace --features lsp \
  --manifest-path "$archive_dir/Patina-stage0/Cargo.toml"
```

Archive SHA-256: `7c9a0dc9d9558bcd32b654478ab5ab04135f1a4ef7acfa3ee216859e6ad478f6`.

The inactive compiler-driver, parser, Cargo-backed Tare, and LSP integration tests outside the archive are retained as migration inputs. They depend on APIs or semantics from the old pipeline and are not part of the active workspace test result. The old Tare sources are preserved in `tare/legacy/`. The active `tare` workspace crate builds payloads through `patinac`; its regression lives in `tare/tests/mixed_project.rs`.

## Self-hosting gate

Port compiler components to idiomatic `.ptn` only once the active compiler can check and emit them natively. Then build a Patina-authored Stage 1 with the Rust host bootstrap and use Stage 1 to build Stage 2 from the same `.ptn` sources. Pin compiler, LLVM, runtime, and target inputs; run the same semantic and executable regressions with both stages and compare normalized artifacts. Record any remaining host LLVM bridge explicitly. Nothing in the current repository meets this self-hosting gate yet.
