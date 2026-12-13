use super::{Block, ExprKind, Parser, Statement};
use crate::compiler::{
    error::Diagnostic,
    tokenizer::{Delimiter as D, Keyword as K, Operator as O, TokenType as T},
};

impl Parser<'_> {
    pub(super) fn block(&mut self) -> Result<Block, Diagnostic> {
        let start = self.delimiter(D::LeftBrace, "{")?.start;
        let mut statements = Vec::new();
        let mut tail = None;
        while !matches!(self.peek(), Some(T::Delimiter(D::RightBrace))) {
            if self.take(T::Keyword(K::Let)).is_some() {
                let mutable = self.take(T::Keyword(K::Mut)).is_some();
                let name = self.name()?;
                let ty = self
                    .take(T::Delimiter(D::Colon))
                    .map(|_| self.ty())
                    .transpose()?;
                let init = self
                    .take(T::Operator(O::Assign))
                    .map(|_| self.expr())
                    .transpose()?;
                if ty.is_none() && init.is_none() {
                    return Err(Diagnostic::new(
                        name.span,
                        "a binding without an initializer needs an explicit type",
                    ));
                }
                self.delimiter(D::Semicolon, ";")?;
                statements.push(Statement::Let {
                    name,
                    mutable,
                    ty,
                    init,
                });
                continue;
            }
            let grouped = matches!(self.peek(), Some(T::Delimiter(D::LeftParen)));
            let expr = self.expr()?;
            if self.take(T::Operator(O::Assign)).is_some() {
                if !matches!(expr.kind, ExprKind::Local(_) | ExprKind::Deref(_)) {
                    return Err(Diagnostic::new(
                        expr.span,
                        "assignment requires a local binding or dereference",
                    ));
                }
                let value = self.expr()?;
                self.delimiter(D::Semicolon, ";")?;
                statements.push(Statement::Assign(expr, value));
            } else {
                let semicolon = self.take(T::Delimiter(D::Semicolon)).is_some();
                let block_statement = !grouped
                    && self.peek().is_some()
                    && self.peek() != Some(&T::Delimiter(D::RightBrace))
                    && matches!(
                        expr.kind,
                        ExprKind::Block(_)
                            | ExprKind::Unsafe(_)
                            | ExprKind::If(..)
                            | ExprKind::Match(..)
                    );
                if semicolon || block_statement {
                    statements.push(Statement::Effect {
                        value: expr,
                        semicolon,
                    });
                } else {
                    tail = Some(Box::new(expr));
                    break;
                }
            }
        }
        let end = self.delimiter(D::RightBrace, "}")?.end;
        Ok(Block {
            statements,
            tail,
            span: start..end,
        })
    }
}
