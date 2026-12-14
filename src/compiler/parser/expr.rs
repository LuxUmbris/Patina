use super::{
    Block, BorrowKind, Comparison, Expr, ExprKind, ItemPath, Logical, MatchArm, Parser, PathRoot,
    Pattern,
};
use crate::compiler::{
    error::Diagnostic,
    tokenizer::{Delimiter as D, Keyword as K, Operator as O, TokenType as T},
};

impl Parser<'_> {
    pub(super) fn expr(&mut self) -> Result<Expr, Diagnostic> {
        if self.depth == 256 {
            return Err(self.error("expression nesting limit exceeded"));
        }
        self.depth += 1;
        let result = if let Some(keyword) = self.take(T::Keyword(K::Return)) {
            self.return_expression(keyword)
        } else {
            self.logical_or()
        };
        self.depth -= 1;
        result
    }

    fn return_expression(&mut self, keyword: super::Span) -> Result<Expr, Diagnostic> {
        let value = match self.peek() {
            None | Some(T::Delimiter(D::Semicolon | D::RightBrace | D::RightParen | D::Comma)) => {
                None
            }
            _ => Some(Box::new(self.expr()?)),
        };
        let end = value.as_ref().map_or(keyword.end, |expr| expr.span.end);
        Ok(Expr {
            span: keyword.start..end,
            kind: ExprKind::Return(value),
        })
    }

    fn logical_or(&mut self) -> Result<Expr, Diagnostic> {
        self.logical_chain(Logical::Or, O::LogicalOr, Self::logical_and)
    }

    fn logical_and(&mut self) -> Result<Expr, Diagnostic> {
        self.logical_chain(Logical::And, O::LogicalAnd, Self::comparison)
    }

    fn logical_chain(
        &mut self,
        kind: Logical,
        token: O,
        operand: fn(&mut Self) -> Result<Expr, Diagnostic>,
    ) -> Result<Expr, Diagnostic> {
        let first = operand(self)?;
        let token = T::Operator(token);
        if self.peek() != Some(&token) {
            return Ok(first);
        }
        let start = first.span.start;
        let mut values = vec![first];
        loop {
            self.next();
            let next = operand(self)?;
            let end = next.span.end;
            values.push(next);
            if self.peek() != Some(&token) {
                return Ok(Expr {
                    span: start..end,
                    kind: ExprKind::Logical(kind, values),
                });
            }
        }
    }

    fn comparison(&mut self) -> Result<Expr, Diagnostic> {
        let lhs = self.division()?;
        let op = match self.peek() {
            Some(T::Operator(O::Equal)) => Comparison::Eq,
            Some(T::Operator(O::NotEqual)) => Comparison::Ne,
            Some(T::Operator(O::LessThan)) => Comparison::Lt,
            Some(T::Operator(O::LessEqual)) => Comparison::Le,
            Some(T::Operator(O::GreaterThan)) => Comparison::Gt,
            Some(T::Operator(O::GreaterEqual)) => Comparison::Ge,
            _ => return Ok(lhs),
        };
        self.next();
        let rhs = self.division()?;
        let span = lhs.span.start..rhs.span.end;
        Ok(Expr {
            span,
            kind: ExprKind::Compare(op, Box::new(lhs), Box::new(rhs)),
        })
    }

    fn division(&mut self) -> Result<Expr, Diagnostic> {
        let lhs = self.atom()?;
        if self.take(T::Operator(O::Slash)).is_none() {
            return Ok(lhs);
        }
        let rhs = self.atom()?;
        if self.peek() == Some(&T::Operator(O::Slash)) {
            return Err(self.error("parenthesize chained division"));
        }
        Ok(Expr {
            span: lhs.span.start..rhs.span.end,
            kind: ExprKind::Divide(Box::new(lhs), Box::new(rhs)),
        })
    }

    fn atom(&mut self) -> Result<Expr, Diagnostic> {
        let start = self.span().start;
        let kind = match self.peek() {
            Some(T::Operator(O::LogicalNot)) => {
                let operator = self.next();
                let value = self.atom()?;
                let end = value.span.end;
                let false_value = Expr {
                    kind: ExprKind::Bool(false),
                    span: operator.clone(),
                };
                return Ok(Expr {
                    kind: ExprKind::Compare(Comparison::Eq, Box::new(value), Box::new(false_value)),
                    span: operator.start..end,
                });
            }
            Some(T::Operator(O::BitwiseAnd | O::Asterisk)) => {
                let borrow = self.peek() == Some(&T::Operator(O::BitwiseAnd));
                self.next();
                let mutable = borrow && self.take(T::Keyword(K::Mut)).is_some();
                let through_loan = borrow && self.take(T::Operator(O::Asterisk)).is_some();
                let name = self.name()?;
                return Ok(Expr {
                    span: start..name.span.end,
                    kind: if borrow {
                        ExprKind::Borrow {
                            target: name,
                            kind: if mutable {
                                BorrowKind::Mutable
                            } else {
                                BorrowKind::Shared
                            },
                            through_loan,
                        }
                    } else {
                        ExprKind::Deref(name)
                    },
                });
            }
            Some(T::Keyword(K::If)) => {
                self.next();
                let condition = self.expr()?;
                let then = self.block()?;
                let otherwise = if self.take(T::Keyword(K::Else)).is_some() {
                    self.block()?
                } else {
                    Block {
                        statements: Vec::new(),
                        tail: None,
                        span: then.span.end..then.span.end,
                    }
                };
                let span = start..otherwise.span.end;
                return Ok(Expr {
                    span,
                    kind: ExprKind::If(Box::new(condition), then, otherwise),
                });
            }
            Some(T::Keyword(K::Match)) => return self.match_expression(),
            Some(T::Keyword(K::Unsafe)) => {
                self.next();
                let block = self.block()?;
                return Ok(Expr {
                    span: start..block.span.end,
                    kind: ExprKind::Unsafe(block),
                });
            }
            Some(T::Delimiter(D::LeftBrace)) => {
                let block = self.block()?;
                return Ok(Expr {
                    span: block.span.clone(),
                    kind: ExprKind::Block(block),
                });
            }
            Some(T::Delimiter(D::LeftParen)) => {
                self.next();
                if let Some(close) = self.take(T::Delimiter(D::RightParen)) {
                    return Ok(Expr {
                        span: start..close.end,
                        kind: ExprKind::Unit,
                    });
                }
                let mut expr = self.expr()?;
                let close = self.delimiter(D::RightParen, ")")?;
                expr.span = start..close.end;
                return Ok(expr);
            }
            Some(
                T::Operator(O::Minus)
                | T::UintLiteral(_)
                | T::BigUintLiteral(_)
                | T::FloatLiteral(_),
            ) => {
                return self.number();
            }
            Some(T::Keyword(K::True | K::False)) => {
                ExprKind::Bool(self.peek() == Some(&T::Keyword(K::True)))
            }
            None => return Err(self.error("expected an expression, found end of file")),
            _ => return self.name_expression(),
        };
        Ok(Expr {
            kind,
            span: self.next(),
        })
    }

    fn match_expression(&mut self) -> Result<Expr, Diagnostic> {
        let start = self.next().start;
        let subject = self.expr()?;
        self.delimiter(D::LeftBrace, "{")?;
        let mut arms = Vec::new();
        let end = loop {
            if let Some(close) = self.take(T::Delimiter(D::RightBrace)) {
                break close.end;
            }
            let start = self.span().start;
            let (pattern, end) = match self.peek() {
                Some(T::Operator(O::Wildcard)) => (Pattern::Wildcard, self.next().end),
                Some(T::Keyword(K::True | K::False)) => {
                    let value = self.peek() == Some(&T::Keyword(K::True));
                    (Pattern::Bool(value), self.next().end)
                }
                Some(T::Operator(O::Minus) | T::UintLiteral(_) | T::BigUintLiteral(_)) => {
                    let expr = self.number()?;
                    let ExprKind::Integer { value, .. } = expr.kind else {
                        return Err(Diagnostic::new(
                            expr.span,
                            "floating-point match patterns are unsupported",
                        ));
                    };
                    (Pattern::Integer(value), expr.span.end)
                }
                _ => return Err(self.error("expected an integer, boolean, or `_` match pattern")),
            };
            self.take(T::Operator(O::FatArrow))
                .ok_or_else(|| self.error("expected `=>` after the match pattern"))?;
            let body = self.expr()?;
            if self.take(T::Delimiter(D::Comma)).is_none()
                && self.peek() != Some(&T::Delimiter(D::RightBrace))
                && !matches!(
                    body.kind,
                    ExprKind::Block(_)
                        | ExprKind::Unsafe(_)
                        | ExprKind::If(..)
                        | ExprKind::Match(..)
                )
            {
                return Err(self.error("expected `,` between match arms"));
            }
            arms.push(MatchArm {
                pattern,
                span: start..end,
                body,
            });
        };
        Ok(Expr {
            span: start..end,
            kind: ExprKind::Match(Box::new(subject), arms),
        })
    }

    fn name_expression(&mut self) -> Result<Expr, Diagnostic> {
        let start = self.span().start;
        let (root, prefixed) = match self.peek() {
            Some(T::Keyword(K::Payload))
                if &self.source[self.span()] == if self.rust { "crate" } else { "payload" } =>
            {
                self.next();
                self.path_separator()?;
                (PathRoot::Package, true)
            }
            Some(T::Keyword(K::SelfAccess)) => {
                self.next();
                self.path_separator()?;
                (PathRoot::Relative, true)
            }
            Some(T::Keyword(K::Super)) => {
                let mut count = 0;
                while self.take(T::Keyword(K::Super)).is_some() {
                    self.path_separator()?;
                    count += 1;
                }
                (PathRoot::Parent(count), true)
            }
            _ => (PathRoot::Relative, false),
        };
        let name = self
            .name()
            .map_err(|_| self.error("expected a scalar expression"))?;
        if !prefixed
            && !matches!(
                self.peek(),
                Some(T::Operator(O::PathAccess) | T::Delimiter(D::LeftParen))
            )
        {
            return Ok(Expr {
                span: name.span.clone(),
                kind: ExprKind::Local(name),
            });
        }
        let mut segments = vec![name];
        while self.take(T::Operator(O::PathAccess)).is_some() {
            segments.push(self.name()?);
        }
        let span = start..segments.last().unwrap().span.end;
        let path = ItemPath {
            root,
            qualified: prefixed || segments.len() > 1,
            segments,
        };
        let kind = if self.take(T::Delimiter(D::LeftParen)).is_some() {
            ExprKind::Call(path, self.list(Self::expr)?)
        } else {
            ExprKind::Item(path)
        };
        Ok(Expr { span, kind })
    }

    fn path_separator(&mut self) -> Result<(), Diagnostic> {
        self.take(T::Operator(O::PathAccess))
            .map(|_| ())
            .ok_or_else(|| self.error("expected `::` after the module prefix"))
    }

    fn number(&mut self) -> Result<Expr, Diagnostic> {
        let start = self.span().start;
        let negative = self.take(T::Operator(O::Minus)).is_some();
        let message = "integer literal does not fit i32";
        let Some(token) = self.rest.first() else {
            return Err(self.error("expected a numeric literal"));
        };
        if matches!(token.tok_type, T::FloatLiteral(_)) {
            let suffix = token.suffix.as_deref();
            if suffix != Some("f32") && (self.rust || suffix.is_some()) {
                return Err(self.error("only `f32` floats are supported; use the `f32` suffix"));
            }
            let span = self.span();
            // Parse directly as f32 to avoid an intermediate f64 rounding.
            let spelling = &self.source[span.start..span.end - suffix.map_or(0, str::len)];
            let value = spelling
                .replace('_', "")
                .parse::<f32>()
                .ok()
                .filter(|n| n.is_finite())
                .ok_or_else(|| self.error("floating-point literal does not fit f32"))?;
            let end = self.next().end;
            return Ok(Expr {
                span: start..end,
                kind: ExprKind::Float(if negative { -value } else { value }),
            });
        }
        if token.suffix.as_deref().is_some_and(|s| s != "i32") {
            return Err(self.error("only the `i32` integer suffix is supported"));
        }
        let magnitude = match token.tok_type {
            T::UintLiteral(value) => i128::try_from(value).map_err(|_| self.error(message))?,
            T::BigUintLiteral(_) => return Err(self.error(message)),
            _ => return Err(self.error("expected an integer literal")),
        };
        let value = if negative { -magnitude } else { magnitude };
        let suffixed = token.suffix.is_some();
        let end = self.next().end;
        Ok(Expr {
            span: start..end,
            kind: ExprKind::Integer { value, suffixed },
        })
    }
}
