//! Comparisons, stated rather than spelled.
//!
//! LLVM packs two decisions into one token. `slt` and `ult` are the same
//! relation over the same bits — the letter is a claim about how the operands
//! are read, and a wrong one still verifies: a negative index read unsigned is
//! a huge positive that passes an upper-bound test. `oeq` and `une` are the
//! same trap for floats, over what a NaN answers.
//!
//! So each is two things here, and the reading is a value sema stamps rather
//! than a letter an author types.

use inkwell::{FloatPredicate, IntPredicate};

/// How an integer operand's bits are read.
///
/// One name for a question the counted loop, the window guard and every
/// comparison were each asking with their own enum or a positional `bool`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signedness {
    Signed,
    Unsigned,
}

impl Signedness {
    /// The reading a boolean signed-flag names — the one door where a `bool`
    /// becomes one, because `IntKind::is_signed` and the front end's own
    /// signedness enum are spelled that way and the kernel cannot name the
    /// second (R-09).
    pub fn from_signed(signed: bool) -> Self {
        if signed {
            Signedness::Signed
        } else {
            Signedness::Unsigned
        }
    }
}

/// An ordering, with no reading attached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrderRel {
    Lt,
    Le,
    Gt,
    Ge,
}

/// An integer comparison.
///
/// Only an ordering carries a reading, because only an ordering has one:
/// equality is one instruction either way, and asking a caller for a
/// signedness there would be asking for an answer the door discards.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntCmp {
    Eq,
    Ne,
    Ordered { rel: OrderRel, of: Signedness },
}

impl IntCmp {
    /// `rel` read over two's-complement values.
    pub fn signed(rel: OrderRel) -> Self {
        IntCmp::Ordered {
            rel,
            of: Signedness::Signed,
        }
    }

    /// `rel` read over the bit pattern as a non-negative number.
    pub fn unsigned(rel: OrderRel) -> Self {
        IntCmp::Ordered {
            rel,
            of: Signedness::Unsigned,
        }
    }

    /// For a site that holds a reading rather than knowing one — the shape
    /// sema's stamps arrive in.
    pub fn ordered(rel: OrderRel, of: Signedness) -> Self {
        IntCmp::Ordered { rel, of }
    }

    pub(crate) fn llvm(self) -> IntPredicate {
        use IntPredicate as P;
        use OrderRel::{Ge, Gt, Le, Lt};
        use Signedness::Signed;

        match self {
            IntCmp::Eq => P::EQ,
            IntCmp::Ne => P::NE,
            IntCmp::Ordered {
                rel: Lt,
                of: Signed,
            } => P::SLT,
            IntCmp::Ordered {
                rel: Le,
                of: Signed,
            } => P::SLE,
            IntCmp::Ordered {
                rel: Gt,
                of: Signed,
            } => P::SGT,
            IntCmp::Ordered {
                rel: Ge,
                of: Signed,
            } => P::SGE,
            IntCmp::Ordered { rel: Lt, .. } => P::ULT,
            IntCmp::Ordered { rel: Le, .. } => P::ULE,
            IntCmp::Ordered { rel: Gt, .. } => P::UGT,
            IntCmp::Ordered { rel: Ge, .. } => P::UGE,
        }
    }
}

/// A float comparison, one variant per source operator.
///
/// Floats have no signedness; what LLVM fuses in is the NaN answer, and each
/// variant carries the one its operator means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FloatCmp {
    /// `==` — false when either operand is NaN.
    Eq,
    /// `!=` — **true** when either operand is NaN, so not [`Self::Eq`]'s token
    /// negated.
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    /// `a` or `b` is NaN: a question about the operands, not a relation.
    IsNan,
}

impl FloatCmp {
    pub(crate) fn llvm(self) -> FloatPredicate {
        use FloatPredicate as P;

        match self {
            FloatCmp::Eq => P::OEQ,
            FloatCmp::Ne => P::UNE,
            FloatCmp::Lt => P::OLT,
            FloatCmp::Le => P::OLE,
            FloatCmp::Gt => P::OGT,
            FloatCmp::Ge => P::OGE,
            FloatCmp::IsNan => P::UNO,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The reading picks the token, and only for an ordering.
    #[test]
    fn test_the_reading_picks_the_signed_or_unsigned_token() {
        assert_eq!(IntCmp::signed(OrderRel::Lt).llvm(), IntPredicate::SLT);
        assert_eq!(IntCmp::unsigned(OrderRel::Lt).llvm(), IntPredicate::ULT);
        assert_eq!(IntCmp::Eq.llvm(), IntPredicate::EQ);
    }

    /// No two comparisons reach one token: a reading that changed nothing, or
    /// two relations that collapsed, is a distinction the door drops.
    #[test]
    fn test_no_two_comparisons_reach_one_token() {
        let rels = [OrderRel::Lt, OrderRel::Le, OrderRel::Gt, OrderRel::Ge];
        let mut seen = vec![IntCmp::Eq.llvm(), IntCmp::Ne.llvm()];
        seen.extend(rels.iter().map(|r| IntCmp::signed(*r).llvm()));
        seen.extend(rels.iter().map(|r| IntCmp::unsigned(*r).llvm()));
        for (i, a) in seen.iter().enumerate() {
            for b in seen.iter().skip(i + 1) {
                assert_ne!(a, b, "two comparisons reached one predicate");
            }
        }
    }

    /// `==` and `!=` are not one token negated: a NaN answers false to the
    /// first and true to the second, and making them symmetric would invert a
    /// branch on every NaN.
    #[test]
    fn test_float_equality_and_inequality_disagree_about_a_nan() {
        assert_eq!(FloatCmp::Eq.llvm(), FloatPredicate::OEQ);
        assert_eq!(FloatCmp::Ne.llvm(), FloatPredicate::UNE);
        assert_eq!(FloatCmp::IsNan.llvm(), FloatPredicate::UNO);
    }
}
