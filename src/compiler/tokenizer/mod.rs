use crate::compiler::error::SourcePreview;
use std::fmt::Display;

mod r#impl;
pub mod token;
pub use r#impl::{RustEdition, Tokenizer};
pub use token::{Delimiter, Keyword, Operator, Token, TokenType};

#[derive(Clone, Debug)]
pub struct Error {
    message: String,
    span: std::ops::Range<usize>,
    preview: SourcePreview,
    mod_name: String,
}

impl Error {
    pub fn span(&self) -> std::ops::Range<usize> {
        self.span.clone()
    }

    pub fn message(&self) -> &str {
        &self.message
    }
}

impl Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.preview.render(f, &self.mod_name, &self.message)
    }
}

impl std::error::Error for Error {}
