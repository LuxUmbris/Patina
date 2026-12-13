use crate::compiler::{
    error::Diagnostic,
    hir::{self, Callee, Scalar, Ty},
    parser as ast,
};

use super::{
    domain::{Domain, float_rank, reverse},
    pure::Normalizer,
};
use ast::{Comparison, Expr, ExprKind, Span};

#[derive(Default)]
pub(in crate::compiler) struct Contract {
    pub(super) requires: Vec<Clause>,
    pub(super) ensures: Vec<Clause>,
}

pub(super) struct Clause {
    pub test: Test,
    pub span: Span,
}

#[derive(Clone, Copy)]
pub(super) struct Test {
    pub subject: Subject,
    pub op: Comparison,
    pub bound: i64,
    pub taken: bool,
}

impl Test {
    pub fn proved_by(self, domain: &Domain) -> bool {
        domain
            .restricted(self.op, self.bound, !self.taken)
            .is_none()
    }
}

#[derive(Clone, Copy)]
pub(super) enum Subject {
    Parameter(usize),
    Result,
    Constant(i64),
}

#[derive(Clone, Copy)]
pub(super) enum Term {
    Atom(Subject, Ty),
    Predicate(Test),
}

impl Term {
    pub fn scalar(value: Scalar) -> Self {
        let rank = match value {
            Scalar::I32(n) => i64::from(n),
            Scalar::F32(n) => float_rank(n),
            Scalar::Bool(b) => i64::from(b),
        };
        Self::Atom(Subject::Constant(rank), value.ty())
    }

    pub fn ty(self) -> Ty {
        match self {
            Self::Atom(_, ty) => ty,
            Self::Predicate(_) => Ty::Bool,
        }
    }

    fn test(self) -> Option<Test> {
        match self {
            Self::Predicate(test) => Some(test),
            Self::Atom(subject, Ty::Bool) => Some(Test {
                subject,
                op: Comparison::Eq,
                bound: 1,
                taken: true,
            }),
            _ => None,
        }
    }

    pub fn compare(op: Comparison, lhs: Self, rhs: Self) -> Option<Self> {
        use Subject::Constant;
        use Term::{Atom, Predicate};
        if lhs.ty() != rhs.ty()
            || lhs.ty() == Ty::Unit
            || (lhs.ty() == Ty::Bool && !matches!(op, Comparison::Eq | Comparison::Ne))
        {
            return None;
        }
        let (subject, op, bound) = match (lhs, rhs) {
            (Atom(Constant(left), _), Atom(Constant(right), _)) => {
                return Some(Self::scalar(Scalar::Bool(
                    Domain::constant(left).proves(op, right),
                )));
            }
            (Atom(subject, _), Atom(Constant(n), _)) => (subject, op, n),
            (Atom(Constant(n), _), Atom(subject, _)) => (subject, reverse(op), n),
            (Predicate(mut test), Atom(Constant(n), _))
            | (Atom(Constant(n), _), Predicate(mut test)) => {
                // Keep negative floating-point comparisons unordered-aware.
                test.taken ^= (n == 0) == matches!(op, Comparison::Eq);
                return Some(Predicate(test));
            }
            _ => return None,
        };
        Some(Predicate(Test {
            subject,
            op,
            bound,
            taken: true,
        }))
    }
}

pub(in crate::compiler) fn resolve(
    item: &ast::Function,
    function: &hir::Function,
    functions: &[hir::Function],
    constant: impl Fn(&Expr) -> Result<Option<Scalar>, Diagnostic>,
    callee: impl Fn(&ast::ItemPath, &Span) -> Result<Callee, Diagnostic>,
) -> Result<Contract, Diagnostic> {
    let clauses = |input: &[Expr], post: bool| {
        input
            .iter()
            .map(|expr| {
                let mut normalizer =
                    Normalizer::new(item, function, functions, &constant, &callee, post);
                let test = normalizer
                    .term(expr)?
                    .test()
                    .ok_or_else(|| reject(&expr.span, post))?;
                Ok(Clause {
                    test,
                    span: expr.span.clone(),
                })
            })
            .collect::<Result<Vec<_>, _>>()
    };
    Ok(Contract {
        requires: clauses(&item.requires, false)?,
        ensures: clauses(&item.ensures, true)?,
    })
}

pub(super) fn coerce_float_bound(term: Term, source: &Expr, other: Ty) -> Term {
    if other == Ty::F32
        && matches!(
            source.kind,
            ExprKind::Integer {
                suffixed: false,
                ..
            }
        )
        && let Term::Atom(Subject::Constant(n), Ty::I32) = term
    {
        return Term::scalar(Scalar::F32(n as f32));
    }
    term
}

pub(super) fn reject(span: &Span, post: bool) -> Diagnostic {
    let subject = if post { "the result" } else { "a parameter" };
    Diagnostic::new(
        span.clone(),
        format!(
            "contract predicates must compare {subject} with a scalar literal or constant, or be boolean atoms"
        ),
    )
}
