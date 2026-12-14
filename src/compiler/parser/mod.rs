use super::error::Diagnostic;
use super::tokenizer::{Delimiter as D, Keyword as K, Token, TokenType as T};

mod ast;
mod block;
mod expr;
mod item;

pub(crate) use ast::{
    Block, BorrowKind, CImport, Comparison, ConstDecl, Expr, ExprKind, File, Function, ItemPath,
    Logical, MatchArm, ModuleDecl, Name, PathRoot, Pattern, Span, Statement, TypeSyntax,
};

pub(crate) fn parse(source: &str, tokens: &[Token], rust: bool) -> Result<File, Diagnostic> {
    let mut parser = Parser {
        source,
        rest: tokens,
        rust,
        depth: 0,
    };
    let mut file = File::default();
    while parser.peek().is_some() {
        parser.item(&mut file)?;
    }
    Ok(file)
}

struct Parser<'a> {
    source: &'a str,
    rest: &'a [Token],
    rust: bool,
    depth: usize,
}

impl Parser<'_> {
    fn peek(&self) -> Option<&T> {
        self.rest.first().map(|t| &t.tok_type)
    }

    fn take(&mut self, kind: T) -> Option<Span> {
        (self.peek() == Some(&kind)).then(|| self.next())
    }

    fn next(&mut self) -> Span {
        let span = self.span();
        if !self.rest.is_empty() {
            self.rest = &self.rest[1..];
        }
        span
    }

    fn span(&self) -> Span {
        self.rest
            .first()
            .map_or(self.source.len()..self.source.len(), |t| {
                t.pos as usize..(t.pos + t.length) as usize
            })
    }

    fn error(&self, message: impl Into<String>) -> Diagnostic {
        Diagnostic::new(self.span(), message)
    }

    fn delimiter(&mut self, delimiter: D, spelling: &str) -> Result<Span, Diagnostic> {
        self.take(T::Delimiter(delimiter))
            .ok_or_else(|| self.error(format!("expected `{spelling}`")))
    }

    fn name(&mut self) -> Result<Name, Diagnostic> {
        let span = self.span();
        let text = match self.peek() {
            Some(T::Identifier(name) | T::RawIdentifier(name)) => name.clone(),
            // Legacy token clients classify these spellings as Patina keywords.
            Some(T::Keyword(K::Requires | K::Ensures | K::Newtype | K::Payload))
                if self.rust && &self.source[span.clone()] != "crate" =>
            {
                self.source[span.clone()].to_owned()
            }
            _ => return Err(self.error("expected an identifier")),
        };
        self.next();
        Ok(Name { text, span })
    }

    fn list<E>(
        &mut self,
        mut element: impl FnMut(&mut Self) -> Result<E, Diagnostic>,
    ) -> Result<Vec<E>, Diagnostic> {
        let mut elements = Vec::new();
        while self.take(T::Delimiter(D::RightParen)).is_none() {
            elements.push(element(self)?);
            if self.take(T::Delimiter(D::Comma)).is_none() {
                self.delimiter(D::RightParen, ")")?;
                break;
            }
        }
        Ok(elements)
    }
}
