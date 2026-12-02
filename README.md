# Patina

<p align="center">
  <img src="logo.svg" alt="Patina logo" width="400">
</p>

*<p align="center">Don't account for Errors. Make Errors impossible.</p>*

```Rust
fn divide(x: f32, y: f32) -> result: f32
requires:
    x != 0.0,
ensures:
    result != 0.0,
{
    x / y
}

fn get_positive() -> result: f32
ensures:
    result > 0.0,
{
    10
}

fn main() {
    let result = divide(40.0, get_positive());
    println!("result = {result}");
}
```

## What is different from Rust?

### Semantic checking
Rust, but with semantic checking. There are no compile-time checks. A function has to be manually checked through `if`, `match`, `while`, etc. or `ensure`d. The borrow checker checks if a check is still valid. You can even use runtime-functions in clauses, if they are pure. This is checked by attaching an `unpure` AST-Node to every function that isn't pure. Every function that calls that function get's this tag too. To not get this tag, a function has to satisfy these conditions:
1. The function doesn't take mutable arguments.
2. The function doesn't call unsafe functions or use inline assambly.

### Newtype pattern becomes first-class-citizen
Instead of relying on tupel structs with one field, Patina brings a `newtype` keyword to completely bypass .0 wrapper access while preserving type safety.

## Rust interopability
Patina targets direct Rust-ABI via `extern "Rust"` and a native `[rust_dependencies]` field in the Tare package manager.

## License
This project is licensed under the Apache 2.0 License.