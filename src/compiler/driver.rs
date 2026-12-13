use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    process::ExitCode,
};

use super::{
    backend::{self, OutputKind},
    contracts, hir, initialization, mir,
    source::Sources,
};

const USAGE: &str = "Usage: patinac check <file.ptn|file.rs>\n       patinac build <file.ptn|file.rs> -o <executable>\n       patinac emit <mir|obj|llvm-ir> <file.ptn|file.rs> -o <path>";

enum Emission {
    Mir,
    Native(OutputKind),
}

pub fn cli(args: impl IntoIterator<Item = OsString>) -> ExitCode {
    match run(args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn run(args: impl IntoIterator<Item = OsString>) -> Result<(), String> {
    let mut args = args.into_iter();
    let command = args.next();
    let kind = match command.as_deref().and_then(|arg| arg.to_str()) {
        Some("-h" | "--help") => {
            println!("{USAGE}");
            return Ok(());
        }
        Some("-V" | "--version") => {
            println!(
                "patinac {} (Rust host bootstrap)",
                env!("CARGO_PKG_VERSION")
            );
            return Ok(());
        }
        Some("check") => None,
        Some("build") => Some(Emission::Native(OutputKind::Executable)),
        Some("emit") => {
            let kind = args.next().ok_or("patinac: missing emission kind")?;
            Some(match kind.to_str() {
                Some("mir") => Emission::Mir,
                Some("obj") => Emission::Native(OutputKind::Object),
                Some("llvm-ir") => Emission::Native(OutputKind::LlvmIr),
                _ => {
                    return Err(format!(
                        "patinac: unsupported emission kind `{}`",
                        kind.to_string_lossy()
                    ));
                }
            })
        }
        _ => return Err(USAGE.to_owned()),
    };
    let path = PathBuf::from(args.next().ok_or("patinac: missing source file")?);
    let output = if kind.is_some() {
        if !args.next().is_some_and(|arg| arg == "-o") {
            return Err("patinac: emission requires `-o <path>`".into());
        }
        Some(PathBuf::from(
            args.next().ok_or("patinac: missing output path")?,
        ))
    } else {
        None
    };
    if let Some(extra) = args.next() {
        return Err(format!(
            "patinac: unexpected argument `{}`",
            extra.to_string_lossy()
        ));
    }
    let sources = Sources::load(&path)?;
    let program = hir::check(&sources).map_err(|error| sources.render(error))?;
    let program = mir::lower(program);
    initialization::check(&program).map_err(|error| sources.render(error))?;
    contracts::verify(&program).map_err(|error| sources.render(error))?;
    if let (Some(kind), Some(output)) = (kind, output) {
        if sources.writes_input(&output) {
            return Err("patinac: output would overwrite the source file".into());
        }
        match kind {
            Emission::Mir => write_mir(&program, &output).map_err(|error| {
                format!("patinac: could not write {}: {error}", output.display())
            })?,
            Emission::Native(kind) => backend::emit(&program, &output, kind)
                .map_err(|error| format!("patinac: {error}"))?,
        }
    }
    Ok(())
}

fn write_mir(program: &mir::Module, output: &Path) -> std::io::Result<()> {
    use std::io::Write;

    let output = std::path::absolute(output)?;
    let parent = output.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    write!(file, "{program}")?;
    file.persist(output)?;
    Ok(())
}
