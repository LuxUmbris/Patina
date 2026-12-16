# Patina

<p align="center">
  <img src="logo.svg" alt="Patina logo" width="400">
</p>

*<p align="center">Don't account for Errors. Make Errors impossible.</p>*

Patina is an independent language that aims for Rust source compatibility without relying on Rust's compiler or semantics for Patina programs. Its design centers on statically verified `requires` and `ensures` contracts: unsupported or unproven guarantees must be compile errors, not runtime assertion failures.

## Working bootstrap

`patinac` is currently a Rust-hosted compiler for a scalar subset. Patina's tokenizer and parser produce an AST; name resolution and type checking produce typed HIR. Patina then lowers the HIR to its own control-flow MIR, which the Inkwell backend translates to LLVM. It accepts a `.ptn` or Rust 2024 `.rs` root file and its declared modules. Supported forms include concrete functions and calls, `let` and `let mut` locals, standalone `name = expression;` assignments, `if`/`else` and block expressions, scalar comparisons, and `i32` and `f32` division. Supported types are `i32`, `f32`, `bool`, and `()`; unit and mutable parameters are not supported. A `.ptn` entry point may return `i32` as an exit status, whereas a `.rs` entry point must return `()` in this subset.

Decimal float literals default to `f32` in `.ptn`; the current `.rs` subset requires the `f32` suffix. `f32` division follows IEEE semantics and does not imply a nonzero precondition. Chained divisions need parentheses in the current grammar.

Signed `i32` division rounds toward zero. In either source mode, Patina must prove that the divisor is nonzero and that `-2147483648 / -1` cannot occur. For example, `requires: d != 0, d != -1,` suffices for `n / d`; a guard that excludes the minimum dividend can instead allow `-1`. Unlike Rust's runtime checks, an unproved Patina division is a compile-time error, even in a function without contracts. Proofs use the current operands, not facts about earlier values. The verifier can compute a quotient from two known values; general symbolic arithmetic and division inside contract expressions are not yet supported.

MIR has ordered instructions and an explicit terminator in each basic block. Branches pass scalar results to typed join parameters; LLVM lowering translates these parameters to phi nodes and places non-unit locals in stack slots. Before any emission, Patina checks that every local load or borrow has a prior store on all incoming paths and that an immutable local is assigned at most once per path. Delayed declarations require a type (`let x: i32;`). Definite initialization conservatively considers both edges of each conditional. The current CFG is acyclic. `check` and `emit mir` stop before LLVM code generation; the MIR dump is not a stable interchange format.

The Rust ABI, a native standard library and runtime, and self-hosting are not implemented by this bootstrap. C ABI support is limited to the scalar imports and exports described below. The historical Cargo-backed Tare and LSP implementations remain inactive. The active `tare` is a separate executable.

The [parser](src/compiler/parser/) keeps its AST separate from the item, block, and expression grammar. The [backend](src/compiler/backend/) separates LLVM target setup and verification, MIR-to-LLVM lowering, and artifact publication. The driver uses the two module entry points rather than their implementation files.

### Local borrows

Both source modes support `let view = &local;` and reads through `*view` for initialized `bool`, `i32`, and `f32` locals. Multiple shared borrows can coexist, but they prevent writes to the original place. `let view = &mut local;` requires a mutable local and grants exclusive read and write access through `*view`, blocking direct access and any other borrow of that place. Each loan lasts to the end of its declaring block, even after its last use. This is intentionally more conservative than Rust's non-lexical lifetimes.

The reference binding is not a first-class value: it cannot be copied, reassigned, returned, or passed as an argument. `&*view` and `&mut *view` reborrow an active mutable loan. The parent stays suspended until the child binding's block ends, even for a shared child. A write through `*view` replaces the original place's current contract facts without changing snapshots already read from it. Loan markers are checked in MIR and erased before machine code generation; no runtime pointer, alias check, or foreign reference ABI is introduced. Moves and general lifetime inference are not supported.

### Mixed-source modules

Declare `mod helper;` in the root file, then call a `pub fn` from it as `helper::name(...)`. Patina looks for exactly one of `helper.ptn`, `helper.rs`, `helper/mod.ptn`, or `helper/mod.rs`. In either layout, nested modules of `helper` are found under `helper/`. A `.rs` module can call back into `.ptn` using `crate::` for the root; `.ptn` uses `payload::`. Both modes support `self::` and `super::`. Private functions and modules are visible in their declaring module and its descendants. File extensions select syntax per file, not per compilation.

Calls within a compilation use Patina's internal function entries. `pub` controls source visibility; it does not export a native symbol. Patina checks contracts even when the caller is a `.rs` module. This supports mixed-source scalar calls, not external Rust crates or libraries, `use` imports, or Rust `std`.

### C ABI on x86-64 GNU/Linux

In either source mode, `#[unsafe(no_mangle)]` on an `extern "C" fn` definition exports a separate entry point under the function's unqualified name. The supported signature has zero or more `i32` parameters and returns `i32` or `()` (C `int32_t` or `void`, respectively). Export names must be ASCII, cannot be `main` or start with `_`, and must be unique across the compilation. Choose names that also do not collide with symbols supplied by the linker or other objects. `pub` is independent of exporting.

Use `patinac emit obj exports.ptn -o exports.o` to produce an object that a C caller can link. Omit a root `main` when the caller supplies the executable entry point. Foreign callers cannot discharge Patina proof obligations, so exports cannot have `requires` clauses. Patina still verifies their bodies, every call they make, and any `ensures` clauses for unrestricted inputs. There are no runtime contract guards.

In both source modes, declare a C provider with `unsafe extern "C" { fn provider(value: i32) -> i32; }` and call it in a lexical `unsafe` block. Imports follow the same signature and name restrictions as exports, and cannot share a linker name with another import or export in the same compilation. `pub` on a declaration gives it normal source visibility without making calls safe. The caller must supply a provider matching the declaration and its safety requirements. Imported functions cannot declare contracts: each returned value starts with only its type, with no facts about the provider or earlier calls. `unsafe` does not relax Patina's proof checks.

Use `patinac emit obj main.ptn -o main.o` followed by `cc provider.c main.o -o app` for a separately supplied C source (or link a matching provider object). Tare does not yet configure foreign libraries. `extern "Rust"`, unwinding across the C boundary, variadics, and foreign signatures involving pointers, aggregates, or other scalar types are not supported.

### Static scalar contracts

```patina
fn nonzero(x: i32) -> i32
requires: x != 0,
ensures: result != 0,
{ x }

fn main() -> i32 { nonzero(42) }
```

In `.ptn`, `requires:` constrains scalar parameters and `ensures:` constrains the returned value. Clauses can be boolean atoms, scalar comparisons, or eligible pure helper calls. In `f32` predicates an unsuffixed `i32`-range integer literal bound such as `0` is interpreted as an `f32` literal; a named constant keeps its declared type. Comma-separated clauses are conjoined; a trailing comma is optional. `-> name: T` names the result for use in `ensures:` only; otherwise its name is `result`.

Both `.ptn` and `.rs` support module-level `const NAME: T = literal;` for `bool`, `i32`, and `f32`. Constants follow module visibility rules, can be declared after their uses, and are substituted as typed values without emitting storage or native symbols. They can be used in ordinary expressions and in Patina contracts. Initializers must be literals in this subset; constant references in initializers, `const fn`, and named constant patterns are not supported. Rust source that uses a same-module constant name as a `let` or parameter pattern is rejected rather than interpreted as a fresh binding.

Patina checks call arguments and reachable returns before any emission. The verifier narrows possible values on branch edges and keeps a comparison between two evaluated values only when it holds on every incoming path. Assignments replace the local's current value facts, not facts about previously read values. There is no runtime check or external solver, and general arithmetic and transitive inequalities are not inferred. Ordinary calls still need verified postconditions to supply a return-value guarantee; cycles in those dependencies are rejected.

Patina infers a purity tag on typed functions from either source mode. An `unsafe` block or a call to a foreign or impure function makes the containing function impure, even on an unreachable branch. Inline `asm!` is not supported by this bootstrap, so it is rejected before purity analysis. The export attribute `#[unsafe(no_mangle)]` is not an unsafe body operation.

Contracts can call pure scalar helpers, including qualified helpers from `.rs` modules. For example, `requires: below(x, limit),` with `fn below(x: i32, limit: i32) -> bool { x < limit }` reduces to `x < limit`. A test of `below(x, limit)` in an `if` or boolean `match` supplies that comparison on the appropriate edge, but only for the arguments actually evaluated. No guard is required when the inputs already establish the result, such as `below(3, 5)`. Purity by itself does not establish an unknown predicate's truth. The compiler reduces supported statement-free bodies using literals, constants, parameters, comparisons, other eligible calls, and simple `if` expressions. Helpers with `requires`, recursive expansions, and expressions outside this bounded subset are rejected in contracts. Specification calls emit no runtime code. See `examples/valid2.ptn` for pure helpers used as comparison bounds.

When using `if` as proof, bind a call result once and test that binding: `if value > 0.0 { value } else { 2.0 }` proves the result positive, but a second call does not inherit the first call's facts. Both signed zeros compare equal to `0.0`; NaN is unordered and satisfies `!= 0.0` but not `> 0.0`. The verifier does not infer a comparison fact from a division expression. The original float design fixtures (`valid.ptn`, `valid1.ptn`, `invalid.ptn`, and `invalid1.ptn` under `examples/`) still use `println!`, which this bootstrap cannot expand.

`match` expressions work in `.ptn` and `.rs` with `i32` and `bool` subjects. An `i32` match needs a final `_` arm; a `bool` match can instead list both values. Arm expressions must have the same type. Duplicate patterns and arms after complete coverage are errors. Ranges, bindings, guards, and destructuring are not supported yet.

The subject is evaluated once. In `match value { 0 => 42, _ => nonzero(value) }`, the second arm can prove the `x != 0` precondition of `nonzero`. Reassigning `value` can invalidate that fact. Matching a comparison on `true` and `false` gives the same proof facts as branching on it with `if`.

Both source modes support `return value` and unit `return`. An `if` without `else` has a unit fallthrough, so it can be used as an early-return guard without a semicolon. Returning paths do not feed subsequent value joins or initialization checks. Each reachable explicit return and the implicit tail return must satisfy the function's `ensures`; a scalar function cannot fall through without a value. The compiler tracks divergence internally but does not yet support `!` in source type declarations.

Both source modes support short-circuit `&&` and `||` in function bodies. Comparisons bind tighter than `&&`, which binds tighter than `||`. The right operand runs only when needed and is checked with the facts on the edge that reaches it. When a compound condition directly controls an `if` or boolean `match`, each arm receives only facts shared by its incoming paths. Storing the compound result as a `bool` does not preserve those path-specific facts. Contract clauses still use comma-separated conjunctions; `&&` and `||` are not yet supported inside clauses or in helpers being reduced for a clause.

## Build and run

Use the Rust host toolchain and LLVM 23.1.6 development libraries with the X86 backend. `LLVM_SYS_231_PREFIX` selects the LLVM installation; use the [LLVM build helper](crates/cargo-build-llvm/README.md) if needed. The native backend supports hosted x86-64 GNU/Linux and uses the host `cc` driver only for final executable linking.

```sh
cargo install --path crates/cargo-build-llvm
cargo build-llvm --workspace
target/debug/patinac check examples/scalars.ptn
target/debug/patinac emit mir examples/scalars.ptn -o /tmp/patina-scalars.mir
target/debug/patinac emit llvm-ir examples/scalars.ptn -o /tmp/patina-scalars.ll
target/debug/patinac build examples/scalars.ptn -o /tmp/patina-scalars
/tmp/patina-scalars  # exits with status 42
```

### Just build Patinac
Fetches LLVM, compiles it statically and builds patinac.
```sh
cargo build-llvm
```

### Build a mixed-source payload with Tare

Tare lives in the `tare` workspace crate. It can be built on its own with `cargo build --locked -p tare`, without LLVM. To build a payload, keep `tare` and `patinac` in the same directory. The workspace test command builds both; for `cargo test -p tare` alone, build `patinac` in the same Cargo target directory first.

To build the [mixed-source example](examples/mixed/) from the repository root:

```sh
target/debug/tare check --manifest-path examples/mixed/Tare.toml
target/debug/tare build --manifest-path examples/mixed/Tare.toml
examples/mixed/target/tare-native/mixed  # exits with status 42
```

Without `--manifest-path`, Tare finds the nearest `Tare.toml` in the current directory or its ancestors. The manifest requires `[package].name`; `version` is optional metadata and `edition`, if present, must be `"2024"`. With no `[[bin]]`, exactly one of `src/main.ptn` and `src/main.rs` must exist. One explicit `[[bin]]` can select an in-project `path` and optionally override the executable `name`. `check` checks the sources without creating artifacts; `build` also requires a valid entry point and links an executable under `target/tare-native/`.

This slice builds one executable payload at a time. Dependency tables, library targets, workspaces, build scripts, and legacy Cargo options are rejected, not forwarded. Tare does not stage sources, generate a user-project `Cargo.toml`, or invoke Cargo or rustc.

See [bootstrap and self-hosting notes](bootstrap/README.md) and [compiler references and provenance](docs/compiler-references.md).

## License

Apache 2.0. See the [provenance notes](docs/compiler-references.md#licenses) for the current license-file and distribution status.
