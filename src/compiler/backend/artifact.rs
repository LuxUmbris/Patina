use std::{
    fs,
    path::{Path, absolute},
    process::Command,
};

use inkwell::{
    module::Module,
    targets::{FileType, TargetMachine},
};

pub(crate) enum OutputKind {
    LlvmIr,
    Object,
    Executable,
}

pub(super) fn publish(
    module: &Module<'_>,
    machine: &TargetMachine,
    output: &Path,
    kind: OutputKind,
) -> Result<(), String> {
    // Stage alongside the destination so publishing is a single rename, even
    // when the system's temporary directory lives on a different filesystem.
    let output = absolute(output)
        .map_err(|err| format!("could not resolve output path {}: {err}", output.display()))?;
    let parent = output
        .parent()
        .ok_or_else(|| format!("invalid output path: {}", output.display()))?;
    let staging = tempfile::Builder::new()
        .prefix(".patina-")
        .tempdir_in(parent)
        .map_err(|err| format!("could not stage output {}: {err}", output.display()))?;
    let artifact = staging.path().join("artifact");
    match kind {
        OutputKind::LlvmIr => {
            let ir = module.print_to_string();
            write_staged(&artifact, ir.to_bytes())?;
        }
        OutputKind::Object | OutputKind::Executable => {
            let object = machine
                .write_to_memory_buffer(module, FileType::Object)
                .map_err(|err| format!("LLVM object emission failed: {err}"))?;
            if matches!(kind, OutputKind::Executable) {
                let object_path = staging.path().join("patina.o");
                write_staged(&object_path, object.as_slice())?;
                link(&object_path, &artifact)?;
            } else {
                write_staged(&artifact, object.as_slice())?;
            }
        }
    }
    fs::rename(&artifact, &output)
        .map_err(|err| format!("could not publish output {}: {err}", output.display()))
}

fn write_staged(path: &Path, bytes: &[u8]) -> Result<(), String> {
    fs::write(path, bytes)
        .map_err(|err| format!("could not write staged output {}: {err}", path.display()))
}

fn link(object: &Path, output: &Path) -> Result<(), String> {
    let result = Command::new("cc")
        .arg(object)
        .arg("-o")
        .arg(output)
        .output()
        .map_err(|err| format!("could not run host linker driver `cc`: {err}"))?;
    if result.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&result.stderr);
    let stdout = String::from_utf8_lossy(&result.stdout);
    let detail = if stderr.trim().is_empty() {
        stdout
    } else {
        stderr
    };
    let detail = detail.trim();
    let status = result.status;
    if detail.is_empty() {
        Err(format!("host linker driver `cc` failed ({status})"))
    } else {
        Err(format!(
            "host linker driver `cc` failed ({status}): {detail}"
        ))
    }
}
