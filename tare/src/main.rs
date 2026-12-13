mod tare_project;

use std::{
    env,
    ffi::OsString,
    path::PathBuf,
    process::{self, Command},
};
use tare_project::{Project, Result, discover_manifest};

const USAGE: &str = "Usage: tare <build|check> [--manifest-path <Tare.toml>]\n\
                    Tare uses the nearest Tare.toml when no manifest is specified.";

fn run() -> Result<i32> {
    let mut args = env::args_os().skip(1);
    let Some(command) = args.next() else {
        return Err(USAGE.into());
    };
    if command == "--help" || command == "-h" || command == "help" {
        println!("{USAGE}");
        return Ok(0);
    }
    if command == "--version" || command == "-V" {
        println!("tare {}", env!("CARGO_PKG_VERSION"));
        return Ok(0);
    }
    let action = match command.to_str() {
        Some("build") => "build",
        Some("check") => "check",
        _ => return Err(format!("unknown command {command:?}\n{USAGE}").into()),
    };

    let mut manifest = None;
    while let Some(arg) = args.next() {
        if arg == "--help" || arg == "-h" {
            println!("{USAGE}");
            return Ok(0);
        }
        let path = if arg == "--manifest-path" {
            let path = args.next().ok_or("--manifest-path requires a path")?;
            path
        } else if let Some(path) = arg
            .to_str()
            .and_then(|s| s.strip_prefix("--manifest-path="))
        {
            OsString::from(path)
        } else {
            return Err(format!("unknown option {arg:?}\n{USAGE}").into());
        };
        if path.is_empty() {
            return Err("--manifest-path requires a path".into());
        }
        if manifest.replace(PathBuf::from(path)).is_some() {
            return Err("--manifest-path can be specified only once".into());
        }
    }

    let manifest = match manifest {
        Some(path) => path,
        None => discover_manifest(&env::current_dir()?)?,
    };
    let project = Project::load(&manifest)?;
    let compiler =
        env::current_exe()?.with_file_name(format!("patinac{}", env::consts::EXE_SUFFIX));
    if !compiler.is_file() {
        return Err(format!("expected patinac beside tare at {}", compiler.display()).into());
    }
    let mut child = Command::new(&compiler);
    child
        .current_dir(&project.root)
        .arg(action)
        .arg(&project.entry);
    let output = if action == "build" {
        let output = project.output()?;
        child.arg("-o").arg(&output);
        Some(output)
    } else {
        None
    };
    let status = child
        .status()
        .map_err(|error| format!("could not start {}: {error}", compiler.display()))?;
    if status.success()
        && let Some(output) = output
    {
        println!("Built {}", output.display());
    }
    Ok(status.code().unwrap_or(1))
}

fn main() {
    let code = match run() {
        Ok(code) => code,
        Err(error) => {
            eprintln!("tare: {error}");
            1
        }
    };
    process::exit(code);
}
