use crate::compiler::hir::{Comparison, Ty};

// Sorted, disjoint inclusive intervals. NaN is unordered and kept outside them.
#[derive(Clone)]
pub(super) struct Domain {
    intervals: Vec<(i64, i64)>,
    nan: bool,
}

// Non-NaN binary32 values are ordered by signed magnitude; both zeros rank as 0.
pub(super) fn f32_rank(value: f32) -> i64 {
    debug_assert!(!value.is_nan());
    let bits = value.to_bits();
    let magnitude = (bits & 0x7fff_ffff) as i64;
    if bits >> 31 == 0 {
        magnitude
    } else {
        -magnitude
    }
}

pub(super) fn f64_rank(value: f64) -> i64 {
    debug_assert!(!value.is_nan());
    let bits = value.to_bits();
    let magnitude = (bits & 0x7fff_ffff_ffff_ffff) as i64;
    if bits >> 63 == 0 {
        magnitude
    } else {
        -magnitude
    }
}

impl Domain {
    pub(super) fn any(ty: Ty) -> Self {
        let bounds = match ty {
            Ty::Never => unreachable!("a divergent expression has no proof value"),
            Ty::I8 => (i8::MIN.into(), i8::MAX.into()),
            Ty::I16 => (i16::MIN.into(), i16::MAX.into()),
            Ty::I32 => (i32::MIN.into(), i32::MAX.into()),
            Ty::I64 => (i64::MIN, i64::MAX),
            Ty::I128 => (i128::MIN.into(), i128::MAX.into()),
            Ty::U8 => (u8::MIN.into(), u8::MAX.into()),
            Ty::U16 => (u16::MIN.into(), u16::MAX.into()),
            Ty::U32 => (u32::MIN.into(), u32::MAX.into()),
            Ty::U64 => (u64::MIN as i64, u64::MAX as i64),
            Ty::U128 => (u128::MIN as i64, u128::MAX as i64),
            Ty::Bool => (0, 1),
            Ty::Unit => (0, 0),
            Ty::F32 => (f32_rank(f32::NEG_INFINITY), f32_rank(f32::INFINITY)),
            Ty::F64 => (f64_rank(f64::NEG_INFINITY), f64_rank(f64::INFINITY)),
        };
        Self {
            intervals: vec![bounds],
            nan: ty == Ty::F32 || ty == Ty::F64,
        }
    }

    pub(super) fn constant(n: i64) -> Self {
        Self {
            intervals: vec![(n, n)],
            nan: false,
        }
    }

    pub(super) fn singleton(&self) -> Option<i64> {
        match self.intervals.as_slice() {
            [(lo, hi)] if lo == hi && !self.nan => Some(*lo),
            _ => None,
        }
    }

    pub(super) fn self_comparison(&self, op: Comparison) -> Option<bool> {
        use Comparison::*;
        match op {
            Lt | Gt => Some(false),
            _ if !self.nan => Some(op != Ne),
            _ if self.intervals.is_empty() => Some(op == Ne),
            _ => None,
        }
    }

    pub(super) fn restricted(&self, op: Comparison, n: i64, taken: bool) -> Option<Self> {
        use Comparison::*;
        // `NaN <= n` and `NaN > n` are both false, so negate only the ordered part.
        let nan = self.nan && (matches!(op, Ne) == taken);
        let bounds = match if taken { op } else { negate(op) } {
            Eq => &[(n, n)][..],
            Ne => &[(i64::MIN, n - 1), (n + 1, i64::MAX)],
            Lt => &[(i64::MIN, n - 1)],
            Le => &[(i64::MIN, n)],
            Gt => &[(n + 1, i64::MAX)],
            Ge => &[(n, i64::MAX)],
        };
        let mut result = Vec::new();
        for &(lo, hi) in &self.intervals {
            for &(a, b) in bounds {
                let (lo, hi) = (lo.max(a), hi.min(b));
                if lo <= hi {
                    result.push((lo, hi));
                }
            }
        }
        (nan || !result.is_empty()).then_some(Self {
            intervals: result,
            nan,
        })
    }

    pub(super) fn proves(&self, op: Comparison, n: i64) -> bool {
        self.restricted(op, n, false).is_none()
    }

    pub(super) fn join(&mut self, other: Self) {
        self.nan |= other.nan;
        let intervals = &mut self.intervals;
        intervals.extend(other.intervals);
        intervals.sort_unstable();
        let mut count = 0;
        for i in 0..intervals.len() {
            let (lo, hi) = intervals[i];
            if count > 0 && lo <= intervals[count - 1].1 + 1 {
                intervals[count - 1].1 = intervals[count - 1].1.max(hi);
            } else {
                intervals[count] = (lo, hi);
                count += 1;
            }
        }
        intervals.truncate(count);
    }
}

fn negate(op: Comparison) -> Comparison {
    use Comparison::*;
    match op {
        Eq => Ne,
        Ne => Eq,
        Lt => Ge,
        Le => Gt,
        Gt => Le,
        Ge => Lt,
    }
}

pub(super) fn reverse(op: Comparison) -> Comparison {
    use Comparison::*;
    match op {
        Eq | Ne => op,
        Lt => Gt,
        Le => Ge,
        Gt => Lt,
        Ge => Le,
    }
}
