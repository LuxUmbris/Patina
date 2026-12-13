use std::path::Path;

use inkwell::{
    OptimizationLevel,
    context::Context,
    targets::{CodeModel, InitializationConfig, RelocMode, Target, TargetTriple},
};

use super::{OutputKind, artifact, lower::lower};
use crate::compiler::mir::Module;

pub(crate) fn emit(program: &Module, output: &Path, kind: OutputKind) -> Result<(), String> {
    const TRIPLE: &str = "x86_64-unknown-linux-gnu";
    if !cfg!(all(
        target_arch = "x86_64",
        target_os = "linux",
        target_env = "gnu",
        target_pointer_width = "64"
    )) {
        return Err(format!("the native backend requires a {TRIPLE} host"));
    }
    if matches!(kind, OutputKind::Executable) && program.main.is_none() {
        return Err("an executable requires a `main` function".into());
    }

    Target::initialize_native(&InitializationConfig {
        asm_parser: false,
        disassembler: false,
        ..InitializationConfig::default()
    })
    .map_err(|err| format!("could not initialize the native LLVM target: {err}"))?;
    let triple = TargetTriple::create(TRIPLE);
    let target = Target::from_triple(&triple)
        .map_err(|err| format!("LLVM does not support target {TRIPLE}: {err}"))?;
    let machine = target
        .create_target_machine(
            &triple,
            "x86-64",
            "",
            OptimizationLevel::None,
            RelocMode::PIC,
            CodeModel::Default,
        )
        .ok_or_else(|| format!("could not create LLVM target machine for {TRIPLE}"))?;

    let context = Context::create();
    let module = context.create_module("patina");
    module.set_triple(&triple);
    module.set_data_layout(&machine.get_target_data().get_data_layout());
    lower(&context, &module, program)?;
    module
        .verify()
        .map_err(|err| format!("LLVM module verification failed: {err}"))?;

    artifact::publish(&module, &machine, output, kind)
}
