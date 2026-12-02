use crate::essential::StableVec;
use std::error::Error;

pub struct ErrorPos {
    pub line: u64,
    pub col: u64,
}

pub struct ErrorBuffer(StableVec<dyn Error>);

impl ErrorBuffer {
    pub fn new() -> Self {
        Self(StableVec::new())
    }

    pub fn flush() -> Self {
        todo!()
    }
}
