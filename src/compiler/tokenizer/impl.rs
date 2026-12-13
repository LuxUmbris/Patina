use super::Error;
use super::token::{Token, TokenType};
use crate::compiler::error::{ErrorBuffer, SourceLines};
use unicode_normalization::UnicodeNormalization;

#[path = "literal.rs"]
mod literal;
#[path = "scanner.rs"]
mod scanner;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum RustEdition {
    E2015,
    E2018,
    E2021,
    #[default]
    E2024,
}

pub struct Tokenizer<'a> {
    source: &'a str,
    errors: &'a mut ErrorBuffer,
    mod_name: String,
    edition: RustEdition,
    pos: usize,
}

impl<'a> Tokenizer<'a> {
    pub fn new(source: &'a str, mod_name: impl Into<String>, errors: &'a mut ErrorBuffer) -> Self {
        Self {
            source,
            errors,
            mod_name: mod_name.into(),
            edition: RustEdition::default(),
            pos: scanner::source_start(source),
        }
    }

    /// Select lexical rules for older Rust sources. Patina keyword aliases still apply.
    pub fn with_rust_edition(mut self, edition: RustEdition) -> Self {
        self.edition = edition;
        self
    }

    /// Tokenize with the selected Rust edition (2024 by default) and Patina keywords.
    /// A malformed lexeme emits a diagnostic and an `Invalid` token at its source span.
    pub fn tokenize(&mut self) -> Vec<Token> {
        use scanner::Kind;
        let mut tokens = Vec::new();
        let mut source_lines = None;
        while self.pos < self.source.len() {
            let start = self.pos;
            let (raw, mut text) = scanner::next(&self.source[start..], self.edition);
            let end = start + text.len();
            self.pos = end;
            let mut suffix = None;
            let kind = match raw {
                Kind::Whitespace | Kind::LineComment(None) => Ok(None),
                Kind::LineComment(Some(inner)) => {
                    if self.source[end..].starts_with('\n')
                        && let Some(without_cr) = text.strip_suffix('\r')
                    {
                        text = without_cr;
                    }
                    doc_comment(inner, &text[3..]).map(Some)
                }
                Kind::BlockComment { closed: false, .. } => {
                    Err("Unterminated block comment".into())
                }
                Kind::BlockComment { doc, .. } => doc
                    .map(|inner| doc_comment(inner, &text[3..text.len() - 2]))
                    .transpose(),
                Kind::Ident => Ok(Some(self.edition.identifier(text, start))),
                Kind::RawIdent => raw_name(&text[2..], false).map(Some),
                Kind::Lifetime => Ok(Some(TokenType::Lifetime(text[1..].nfc().collect()))),
                Kind::RawLifetime => raw_name(&text[3..], true).map(Some),
                Kind::InvalidLifetime => Err("Invalid lifetime name".into()),
                Kind::Literal { kind, suffix_at } => {
                    let (body, ending) = text.split_at(suffix_at);
                    if !ending.is_empty() {
                        suffix = Some(ending.to_owned());
                    }
                    literal::decode(kind, body, ending).map(Some)
                }
                Kind::ReservedPrefix => Err(format!("Reserved Rust token prefix: {text:?}")),
                Kind::GuardedString => Err("Reserved Rust 2024 guarded string prefix".into()),
                Kind::Unknown => Err(format!("Unexpected input: {text:?}")),
                Kind::Punctuation => Ok(Some(Token::kw_op_or_ident(text, start as u64).tok_type)),
            };
            let tok_type = match kind {
                Ok(Some(tok_type)) => tok_type,
                Ok(None) => continue,
                Err(message) => {
                    let lines = source_lines.get_or_insert_with(|| SourceLines::new(self.source));
                    let span = start..end;
                    self.errors.push(Error {
                        message,
                        preview: lines.preview(span.clone()),
                        span,
                        mod_name: self.mod_name.clone(),
                    });
                    TokenType::Invalid
                }
            };
            tokens.push(Token {
                tok_type,
                pos: start as u64,
                length: text.len() as u64,
                suffix,
            });
        }
        tokens
    }
}

impl RustEdition {
    fn identifier(self, text: &str, start: usize) -> TokenType {
        if self == Self::E2015 && matches!(text, "async" | "await" | "dyn" | "try")
            || self < Self::E2024 && text == "gen"
        {
            TokenType::Identifier(text.to_owned())
        } else if !text.is_ascii() {
            TokenType::Identifier(text.nfc().collect())
        } else {
            Token::kw_op_or_ident(text, start as u64).tok_type
        }
    }
}

fn raw_name(name: &str, lifetime: bool) -> Result<TokenType, String> {
    if matches!(name, "_" | "crate" | "self" | "Self" | "super") {
        let kind = if lifetime { "lifetime" } else { "identifier" };
        return Err(format!("`{name}` cannot be a raw {kind}"));
    }
    let normalized = name.nfc().collect();
    Ok(if lifetime {
        TokenType::RawLifetime(normalized)
    } else {
        TokenType::RawIdentifier(normalized)
    })
}

fn doc_comment(inner: bool, text: &str) -> Result<TokenType, String> {
    let text = literal::normalize_newlines(text);
    if text.contains('\r') {
        return Err("Bare carriage return in documentation comment".into());
    }
    Ok(TokenType::DocComment {
        inner,
        text: text.into_owned(),
    })
}
