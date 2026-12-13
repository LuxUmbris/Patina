mod document;
mod r#impl;

fn main() -> std::process::ExitCode {
    match lsp::run(std::io::stdin().lock(), std::io::stdout().lock()) {
        Ok(true) => std::process::ExitCode::SUCCESS,
        Ok(false) => std::process::ExitCode::FAILURE,
        Err(error) => {
            eprintln!("patina-lsp: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}
