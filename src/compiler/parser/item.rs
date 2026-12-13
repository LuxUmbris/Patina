use super::{CImport, ConstDecl, File, Function, ModuleDecl, Name, Parser, TypeSyntax};
use crate::compiler::{
    error::Diagnostic,
    tokenizer::{Delimiter as D, Keyword as K, Operator as O, TokenType as T},
};

impl Parser<'_> {
    pub(super) fn item(&mut self, file: &mut File) -> Result<(), Diagnostic> {
        if self.take(T::Keyword(K::Unsafe)).is_some() {
            return self.c_imports(file);
        }
        let export = self.take(T::Delimiter(D::Octothorp));
        if export.is_some() {
            self.delimiter(D::LeftBracket, "[")?;
            self.take(T::Keyword(K::Unsafe))
                .ok_or_else(|| self.error("only `#[unsafe(no_mangle)]` is supported"))?;
            self.delimiter(D::LeftParen, "(")?;
            let name = self.name()?;
            if &self.source[name.span.clone()] != "no_mangle" {
                return Err(Diagnostic::new(
                    name.span,
                    "only `#[unsafe(no_mangle)]` is supported",
                ));
            }
            self.delimiter(D::RightParen, ")")?;
            self.delimiter(D::RightBracket, "]")?;
        }
        let public = self.take(T::Keyword(K::Pub)).is_some();
        if let Some(extern_span) = self.take(T::Keyword(K::Extern)) {
            self.c_abi()?;
            if self.peek() == Some(&T::Delimiter(D::LeftBrace)) {
                return Err(self.error("C import blocks require `unsafe extern \"C\"`"));
            }
            if export.is_none() {
                return Err(Diagnostic::new(
                    extern_span,
                    "a C export requires `#[unsafe(no_mangle)]`",
                ));
            }
            self.take(T::Keyword(K::Fn)).ok_or_else(|| {
                self.error("expected `fn`; only C function definitions are supported")
            })?;
            file.functions.push(self.function(public, true)?);
        } else if let Some(span) = export {
            return Err(Diagnostic::new(
                span,
                "`#[unsafe(no_mangle)]` requires an `extern \"C\"` function",
            ));
        } else if self.take(T::Keyword(K::Mod)).is_some() {
            let name = self.name()?;
            self.delimiter(D::Semicolon, ";")?;
            file.modules.push(ModuleDecl { name, public });
        } else if self.take(T::Keyword(K::Fn)).is_some() {
            file.functions.push(self.function(public, false)?);
        } else if self.take(T::Keyword(K::Const)).is_some() {
            let name = self.name()?;
            self.delimiter(D::Colon, ":")?;
            let ty = self.ty()?;
            self.take(T::Operator(O::Assign))
                .ok_or_else(|| self.error("expected `=` in constant declaration"))?;
            let init = self.expr()?;
            self.delimiter(D::Semicolon, ";")?;
            file.constants.push(ConstDecl {
                name,
                public,
                ty,
                init,
            });
        } else {
            return Err(self.error("expected `fn`, `mod`, or `const`"));
        }
        Ok(())
    }

    fn c_abi(&mut self) -> Result<(), Diagnostic> {
        let Some(T::StringLiteral(abi)) = self.peek() else {
            return Err(self.error("expected an explicit ABI string after `extern`"));
        };
        if abi != "C" {
            return Err(self.error(format!("unsupported ABI `{}`", abi.escape_debug())));
        }
        self.next();
        Ok(())
    }

    fn c_imports(&mut self, file: &mut File) -> Result<(), Diagnostic> {
        self.take(T::Keyword(K::Extern))
            .ok_or_else(|| self.error("expected `extern` after `unsafe` at module scope"))?;
        self.c_abi()?;
        self.delimiter(D::LeftBrace, "{")?;
        while self.take(T::Delimiter(D::RightBrace)).is_none() {
            let public = self.take(T::Keyword(K::Pub)).is_some();
            self.take(T::Keyword(K::Fn))
                .ok_or_else(|| self.error("expected `fn` or `}` in C import block"))?;
            let name = self.name()?;
            let params = self.parameters()?;
            let result = if self.take(T::Operator(O::ThinArrow)).is_some() {
                self.ty()?
            } else {
                TypeSyntax::Unit
            };
            self.delimiter(D::Semicolon, ";")?;
            file.c_imports.push(CImport {
                name,
                public,
                params,
                result,
            });
        }
        Ok(())
    }

    fn parameters(&mut self) -> Result<Vec<(Name, TypeSyntax)>, Diagnostic> {
        self.delimiter(D::LeftParen, "(")?;
        self.list(|p| {
            let name = p.name()?;
            p.delimiter(D::Colon, ":")?;
            Ok((name, p.ty()?))
        })
    }

    fn function(&mut self, public: bool, c_export: bool) -> Result<Function, Diagnostic> {
        let name = self.name()?;
        let params = self.parameters()?;
        let (result_name, result) = if self.take(T::Operator(O::ThinArrow)).is_some() {
            let first = self.ty()?;
            if !self.rust && self.take(T::Delimiter(D::Colon)).is_some() {
                let TypeSyntax::Named(label) = first else {
                    return Err(self.error("expected a name before `:` in the return type"));
                };
                (Some(label), self.ty()?)
            } else {
                (None, first)
            }
        } else {
            (None, TypeSyntax::Unit)
        };
        let requires = self.contract_clauses(K::Requires)?;
        let ensures = self.contract_clauses(K::Ensures)?;
        Ok(Function {
            name,
            public,
            c_export,
            params,
            result,
            result_name,
            requires,
            ensures,
            body: self.block()?,
        })
    }

    fn contract_clauses(&mut self, kind: K) -> Result<Vec<super::Expr>, Diagnostic> {
        let mut clauses = Vec::new();
        if self.rust || self.take(T::Keyword(kind)).is_none() {
            return Ok(clauses);
        }
        self.delimiter(D::Colon, ":")?;
        loop {
            clauses.push(self.expr()?);
            if self.take(T::Delimiter(D::Comma)).is_none()
                || matches!(
                    self.peek(),
                    Some(T::Keyword(K::Ensures) | T::Delimiter(D::LeftBrace))
                )
            {
                return Ok(clauses);
            }
        }
    }

    pub(super) fn ty(&mut self) -> Result<TypeSyntax, Diagnostic> {
        if self.take(T::Delimiter(D::LeftParen)).is_some() {
            self.delimiter(D::RightParen, ")")?;
            Ok(TypeSyntax::Unit)
        } else {
            self.name().map(TypeSyntax::Named)
        }
    }
}
