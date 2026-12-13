fn main() -> std::process::ExitCode {
    patinac::compiler::driver::cli(std::env::args_os().skip(1))
}
