use crate::compiler::{
    error::Diagnostic,
    hir::{self, Callee, Scalar, Ty},
    parser as ast,
};

use super::{
    domain::{Domain, f32_rank, f64_rank, reverse},
    pure::Normalizer,
};
use ast::{Comparison, Expr, ExprKind, Span};

#[derive(Default)]
pub(in crate::compiler) struct Contract {
    pub(super) requires: Vec<Clause>,
    pub(super) ensures: Vec<Clause>,
    pub(super) predicate: Option<Test>,
}

pub(super) struct Clause {
    pub predicate: Predicate,
    pub span: Span,
}

#[derive(Clone, Copy)]
pub(super) struct Test {
    pub subject: Subject,
    pub op: Comparison,
    pub bound: Subject,
    pub taken: bool,
}

#[derive(Clone)]
pub(super) enum Predicate {
    Test(Test),
    And(Vec<Predicate>),
    Or(Vec<Predicate>),
}

impl Predicate {
    pub(super) fn and(values: Vec<Self>) -> Self {
        Self::combine(values, true)
    }

    pub(super) fn or(values: Vec<Self>) -> Self {
        Self::combine(values, false)
    }

    fn combine(values: Vec<Self>, and: bool) -> Self {
        let mut combined = Vec::new();
        for value in values {
            match (and, value) {
                (true, Self::And(nested)) | (false, Self::Or(nested)) => combined.extend(nested),
                (_, value) => combined.push(value),
            }
        }
        if and {
            Self::And(combined)
        } else {
            Self::Or(combined)
        }
    }

    pub(super) fn negate(self) -> Self {
        match self {
            Self::Test(mut test) => {
                test.taken = !test.taken;
                Self::Test(test)
            }
            Self::And(values) => Self::or(values.into_iter().map(Self::negate).collect()),
            Self::Or(values) => Self::and(values.into_iter().map(Self::negate).collect()),
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum Subject {
    Parameter(usize),
    Result,
    Constant(i64),
}

#[derive(Clone)]
pub(super) enum Term {
    Atom(Subject, Ty),
    Predicate(Predicate),
}

impl Term {
    pub fn scalar(value: Scalar) -> Self {
        let rank = match value {
            Scalar::Bool(b) => i64::from(b),
            Scalar::I8(n) => i64::from(n),
            Scalar::I16(n) => i64::from(n),
            Scalar::I32(n) => i64::from(n),
            Scalar::I64(n) => n,
            Scalar::I128(n) => n as i64,
            Scalar::U8(n) => i64::from(n),
            Scalar::U16(n) => i64::from(n),
            Scalar::U32(n) => i64::from(n),
            Scalar::U64(n) => n as i64,
            Scalar::U128(n) => n as i64,
            Scalar::Integer(n) => n as i64,
            Scalar::F32(n) => f32_rank(n),
            Scalar::F64(n) => f64_rank(n),
            Scalar::Bool(b) => i64::from(b),
        };
        Self::Atom(Subject::Constant(rank), value.ty())
    }

    pub fn ty(&self) -> Ty {
        match self {
            Self::Atom(_, ty) => *ty,
            Self::Predicate(_) => Ty::Bool,
        }
    }

    pub(super) fn test(self) -> Option<Predicate> {
        match self {
            Self::Predicate(predicate) => Some(predicate),
            Self::Atom(subject, Ty::Bool) => Some(Predicate::Test(Test {
                subject,
                op: Comparison::Eq,
                bound: Subject::Constant(1),
                taken: true,
            })),
            _ => None,
        }
    }

    pub fn compare(op: Comparison, lhs: Self, rhs: Self) -> Option<Self> {
        use Subject::Constant;
        use Term::Atom;
        if lhs.ty() != rhs.ty()
            || lhs.ty() == Ty::Unit
            || (lhs.ty() == Ty::Bool && !matches!(op, Comparison::Eq | Comparison::Ne))
        {
            return None;
        }
        if lhs.ty() == Ty::Bool {
            let left = lhs.test()?;
            let right = rhs.test()?;
            let not_left = left.clone().negate();
            let not_right = right.clone().negate();
            return Some(Self::Predicate(match op {
                Comparison::Eq => Predicate::or(vec![
                    Predicate::and(vec![left.clone(), right]),
                    Predicate::and(vec![not_left, not_right]),
                ]),
                Comparison::Ne => Predicate::or(vec![
                    Predicate::and(vec![left, not_right]),
                    Predicate::and(vec![not_left, right]),
                ]),
                _ => return None,
            }));
        }
        let (subject, op, bound) = match (lhs, rhs) {
            (Atom(Constant(left), _), Atom(Constant(right), _)) => {
                return Some(Self::scalar(Scalar::Bool(
                    Domain::constant(left).proves(op, right),
                )));
            }
            (Atom(Constant(n), _), Atom(subject, _)) => (subject, reverse(op), Constant(n)),
            (Atom(subject, _), Atom(bound, _)) => (subject, op, bound),
            _ => return None,
        };
        Some(Self::Predicate(Predicate::Test(Test {
            subject,
            op,
            bound,
            taken: true,
        })))
    }
}

pub(in crate::compiler) fn resolve(
    id: usize,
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
                let predicate = normalizer
                    .term(expr)?
                    .test()
                    .ok_or_else(|| reject(&expr.span, post))?;
                Ok(Clause {
                    predicate,
                    span: expr.span.clone(),
                })
            })
            .collect::<Result<Vec<_>, _>>()
    };
    Ok(Contract {
        requires: clauses(&item.requires, false)?,
        ensures: clauses(&item.ensures, true)?,
        predicate: Normalizer::new(item, function, functions, &constant, &callee, false)
            .predicate(id),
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
            "contract predicates must reduce to scalar comparisons involving {subject}, or to boolean atoms"
        ),
    )
}
