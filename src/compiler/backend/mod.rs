//! LLVM lowering for the checked, hosted x86-64/Linux scalar slice.

mod artifact;
mod llvm;
mod lower;

pub(crate) use artifact::OutputKind;
pub(crate) use llvm::emit;
