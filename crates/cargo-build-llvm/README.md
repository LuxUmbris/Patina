# cargo-build-llvm

`cargo-build-llvm` is a Cargo subcommand that builds a static LLVM toolchain from `llvm-project` before invoking the project's normal `cargo build`. Its CMake build directory and install prefix are kept under the project's Cargo `target/llvm` directory, so unchanged builds reuse the configured source and compiled objects.

Install from this repository with:

```sh
cargo install --path crates/cargo-build-llvm
cargo build-llvm
```

The project configuration is `LlvmBuild.toml` in the current project root. Feature names map to LLVM backend names and projects:

```toml
[llvm]
version = "23.1.6"

[build]
default_features = ["llvm-x86", "lld"]

[features.llvm-x86]
targets = ["X86"]

[features.llvm-aarch64]
targets = ["AArch64"]

[features.lld]
projects = ["lld"]
```

Select additional LLVM backends with `cargo build-llvm --features llvm-aarch64`. Backend features include `llvm-x86`, `llvm-aarch64`, `llvm-arm`, `llvm-riscv`, `llvm-amdgpu`, `llvm-webassembly`, `llvm-powerpc`, `llvm-nvptx`, `llvm-mips`, `llvm-sparc`, `llvm-systemz`, `llvm-loongarch`, `llvm-bpf`, `llvm-hexagon`, and `llvm-xcore`; `lld` enables LLD. Cargo's `--target`, `CARGO_BUILD_TARGET`, or `[build].target` in `.cargo/config.toml` selects the artifact triple. LLVM backends are separate and selected through these features. To add a cross-compilation CMake toolchain or other LLVM options, supply them through target-specific `cmake_toolchain_file` / `cmake_args` or `build.cmake_args`. Native prerequisites are Git, CMake, and a C++ toolchain. Ninja is used when available; otherwise CMake's Unix Makefiles generator is used.

For cross-compiling the LLVM libraries themselves, provide a target toolchain. The `--target` triple is used as the LLVM default target; a non-host build is rejected unless a CMake toolchain is configured:

```toml
[target."aarch64-unknown-linux-gnu"]
cmake_toolchain_file = "cmake/aarch64-linux.cmake"
cmake_args = ["-DCMAKE_SYSROOT=/opt/aarch64/sysroot"]
```

Toolchain paths are relative to the directory containing `LlvmBuild.toml`. Configuration changes are handled by CMake in the persistent per-version/per-target build directory; `--llvm-clean` removes that target's build and install directories.

Useful subcommand-only options are `--llvm-config PATH`, `--llvm-source PATH` (an existing llvm-project checkout), `--llvm-only`, `--llvm-clean`, and `--llvm-dry-run`. The build wrapper passes normal Cargo build arguments through to the final `cargo build`.
