mod domain;
mod pure;
mod spec;
mod verify;

pub(super) use spec::{Contract, resolve};
pub(super) use verify::verify;
