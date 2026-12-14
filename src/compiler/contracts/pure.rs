use crate::compiler::{
    error::Diagnostic,
    hir::{self, Callee, Scalar, Ty},
    parser as ast,
};

use super::spec::{Predicate, Subject, Term, Test, coerce_float_bound, reject};

pub(super) struct Normalizer<'a, Constant, Resolve> {
    item: &'a ast::Function,
    function: &'a hir::Function,
    functions: &'a [hir::Function],
    constant: &'a Constant,
    resolve: &'a Resolve,
    post: bool,
    active: Vec<usize>,
    fuel: usize,
}

impl<'a, Constant, Resolve> Normalizer<'a, Constant, Resolve>
where
    Constant: Fn(&ast::Expr) -> Result<Option<Scalar>, Diagnostic>,
    Resolve: Fn(&ast::ItemPath, &ast::Span) -> Result<Callee, Diagnostic>,
{
    pub fn new(
        item: &'a ast::Function,
        function: &'a hir::Function,
        functions: &'a [hir::Function],
        constant: &'a Constant,
        resolve: &'a Resolve,
        post: bool,
    ) -> Self {
        Self {
            item,
            function,
            functions,
            constant,
            resolve,
            post,
            active: Vec::new(),
            fuel: 256,
        }
    }

    fn result_label(&self) -> &str {
        self.item
            .result_name
            .as_ref()
            .map_or("result", |name| &name.text)
    }

    pub fn predicate(&mut self, id: usize) -> Option<Test> {
        if self.function.result != Ty::Bool {
            return None;
        }
        let span = &self.item.name.span;
        self.eligible(Callee::Defined(id), span).ok()?;
        let args: Vec<_> = self
            .function
            .params
            .iter()
            .enumerate()
            .map(|(index, &ty)| Term::Atom(Subject::Parameter(index), ty))
            .collect();
        let predicate = self.call(id, &args, span).ok()?.test()?;
        let Predicate::Test(test) = predicate else {
            return None;
        };
        // This is provenance for a tested result, not a return-value summary.
        matches!(test.subject, Subject::Parameter(_)).then_some(test)
    }

    fn step(&mut self, span: &ast::Span) -> Result<(), Diagnostic> {
        // Bound both expansion work and stack depth, including repeated calls in a DAG.
        self.fuel = self.fuel.checked_sub(1).ok_or_else(|| {
            Diagnostic::new(
                span.clone(),
                "contract expression exceeds the normalization limit",
            )
        })?;
        Ok(())
    }

    pub fn term(&mut self, expr: &ast::Expr) -> Result<Term, Diagnostic> {
        use ast::ExprKind;
        self.step(&expr.span)?;
        match &expr.kind {
            ExprKind::Compare(op, lhs, rhs) => {
                let left = self.term(lhs)?;
                let right = self.term(rhs)?;
                let left = coerce_float_bound(left, lhs, right.ty());
                let right = coerce_float_bound(right, rhs, left.ty());
                if left.ty() != right.ty()
                    || left.ty() == Ty::Unit
                    || (left.ty() == Ty::Bool
                        && !matches!(op, ast::Comparison::Eq | ast::Comparison::Ne))
                {
                    return Err(Diagnostic::new(
                        expr.span.clone(),
                        "invalid operand types for contract comparison",
                    ));
                }
                return Term::compare(*op, left, right)
                    .ok_or_else(|| reject(&expr.span, self.post));
            }
            ExprKind::Logical(op, values) => {
                let mut predicates = Vec::with_capacity(values.len());
                for value in values {
                    predicates.push(
                        self.term(value)?
                            .test()
                            .ok_or_else(|| reject(&value.span, self.post))?,
                    );
                }
                Ok(Term::Predicate(match op {
                    ast::Logical::And => Predicate::and(predicates),
                    ast::Logical::Or => Predicate::or(predicates),
                }))
            }
            ExprKind::Call(path, args) => {
                if !path.qualified {
                    let name = &path.segments[0];
                    if (self.post && name.text == self.result_label())
                        || (!self.post
                            && self
                                .item
                                .params
                                .iter()
                                .any(|(param, _)| param.text == name.text))
                    {
                        return Err(Diagnostic::new(
                            name.span.clone(),
                            format!("binding `{}` is not callable", name.text),
                        ));
                    }
                }
                let callee = (self.resolve)(path, &expr.span)?;
                let id = self.eligible(callee, &expr.span)?;
                let mut values = Vec::new();
                for arg in args {
                    values.push(self.term(arg)?);
                }
                self.call(id, &values, &expr.span)
            }
            ExprKind::Unsafe(_) => Err(Diagnostic::new(
                expr.span.clone(),
                "`unsafe` is not allowed in contracts",
            )),
            _ => self.atom(expr),
        }
    }

    fn atom(&self, expr: &ast::Expr) -> Result<Term, Diagnostic> {
        if let ast::ExprKind::Local(name) = &expr.kind {
            if self.post && name.text == self.result_label() {
                return Ok(Term::Atom(Subject::Result, self.function.result));
            }
            if let Some(id) = self
                .item
                .params
                .iter()
                .position(|(p, _)| p.text == name.text)
            {
                if !self.post {
                    return Ok(Term::Atom(Subject::Parameter(id), self.function.params[id]));
                }
                return Err(Diagnostic::new(
                    name.span.clone(),
                    "parameters are not supported in postconditions",
                ));
            }
        }
        if let Some(value) = (self.constant)(expr)? {
            return Ok(Term::scalar(value));
        }
        let ast::ExprKind::Local(name) = &expr.kind else {
            return Err(reject(&expr.span, self.post));
        };
        let message = if self.post {
            format!(
                "unknown postcondition name `{}`; expected `{}`",
                name.text,
                self.result_label()
            )
        } else {
            format!("unknown contract parameter `{}`", name.text)
        };
        Err(Diagnostic::new(name.span.clone(), message))
    }

    fn eligible(&self, callee: Callee, span: &ast::Span) -> Result<usize, Diagnostic> {
        let Callee::Defined(id) = callee else {
            return Err(Diagnostic::new(
                span.clone(),
                "an impure foreign function cannot be called in a contract",
            ));
        };
        let function = &self.functions[id];
        let message = if !function.pure {
            format!(
                "impure function `{}` cannot be called in a contract",
                function.name
            )
        } else if function.has_requires {
            format!(
                "pure function `{}` has preconditions and cannot be called in a contract yet",
                function.name
            )
        } else if self.active.contains(&id) {
            format!(
                "recursive pure function `{}` cannot be evaluated in a contract",
                function.name
            )
        } else {
            return Ok(id);
        };
        Err(Diagnostic::new(span.clone(), message))
    }

    fn call(&mut self, id: usize, args: &[Term], span: &ast::Span) -> Result<Term, Diagnostic> {
        let function = &self.functions[id];
        if args.len() != function.params.len() {
            return Err(Diagnostic::new(
                span.clone(),
                format!(
                    "expected {} arguments, found {}",
                    function.params.len(),
                    args.len()
                ),
            ));
        }
        for (arg, param) in args.iter().zip(&function.params) {
            if arg.ty() != *param {
                return Err(Diagnostic::new(
                    span.clone(),
                    format!("expected {}, found {}", param.name(), arg.ty().name()),
                ));
            }
        }
        self.active.push(id);
        let result = self.body(&function.body, args, span);
        self.active.pop();
        result
    }

    fn body(
        &mut self,
        block: &hir::Block,
        args: &[Term],
        span: &ast::Span,
    ) -> Result<Term, Diagnostic> {
        let tail = block
            .tail
            .as_ref()
            .filter(|_| block.statements.is_empty())
            .ok_or_else(|| self.unsupported(span))?;
        self.value(tail, args, span)
    }

    fn value(
        &mut self,
        expr: &hir::Expr,
        args: &[Term],
        span: &ast::Span,
    ) -> Result<Term, Diagnostic> {
        use hir::ExprKind::*;
        self.step(span)?;
        match &expr.kind {
            I32(n) => Ok(Term::scalar(Scalar::I32(*n))),
            F32(n) => Ok(Term::scalar(Scalar::F32(*n))),
            Bool(b) => Ok(Term::scalar(Scalar::Bool(*b))),
            Parameter(id) => Ok(args[*id].clone()),
            Block(block) => self.body(block, args, span),
            Compare(op, lhs, rhs) => {
                let lhs = self.value(lhs, args, span)?;
                let rhs = self.value(rhs, args, span)?;
                Term::compare(*op, lhs, rhs).ok_or_else(|| self.unsupported(span))
            }
            Call(callee, operands, _) => {
                let id = self.eligible(*callee, span)?;
                let mut values = Vec::new();
                for operand in operands {
                    values.push(self.value(operand, args, span)?);
                }
                self.call(id, &values, span)
            }
            If(cond, yes, no) => {
                let condition = self.value(cond, args, span)?;
                match condition {
                    Term::Atom(Subject::Constant(1), Ty::Bool) => self.body(yes, args, span),
                    Term::Atom(Subject::Constant(0), Ty::Bool) => self.body(no, args, span),
                    _ => {
                        let yes = self.body(yes, args, span)?;
                        let no = self.body(no, args, span)?;
                        match (yes.clone(), no) {
                            (
                                Term::Atom(Subject::Constant(a), Ty::Bool),
                                Term::Atom(Subject::Constant(b), Ty::Bool),
                            ) => {
                                if a == b {
                                    Ok(yes)
                                } else {
                                    Term::compare(ast::Comparison::Eq, condition, yes.clone())
                                        .ok_or_else(|| self.unsupported(span))
                                }
                            }
                            _ => Err(self.unsupported(span)),
                        }
                    }
                }
            }
            _ => Err(self.unsupported(span)),
        }
    }

    fn unsupported(&self, span: &ast::Span) -> Diagnostic {
        let function = &self.functions[*self.active.last().expect("evaluating a pure helper")];
        Diagnostic::new(
            span.clone(),
            format!(
                "pure function `{}` does not reduce to a supported scalar contract expression",
                function.name
            ),
        )
    }
}
