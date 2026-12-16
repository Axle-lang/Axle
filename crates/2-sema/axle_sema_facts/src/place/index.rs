//! How an index expression relates to a loop's induction variable.
//!
//! # Pipeline role
//!
//! The question the loop-unroll analysis (`random_access`) asks of every indexed
//! read in a loop body — is this access scattered? — is a question about the
//! *index*, and it has exactly three answers. An index that does not move reads
//! one slot; an index affine in the induction variable walks the table in order,
//! which the hardware prefetches and the vectoriser can widen; anything else
//! lands somewhere the previous iteration does not predict, and that is the
//! access whose serial `index → load → store` chain the unroll factor exists to
//! overlap.
//!
//! Asking it as a classification of the whole expression, rather than testing
//! whether the index *is spelled* as a bare non-induction `Local`, is what makes
//! the answer hold for a composed index. `count1[seq[idx]]` and
//! `count2[k]` (`let k = seq[idx] * 4 + seq[idx + 1]`) are the same scatter; only
//! the second happens to bind its index to a local first.
//!
//! # The two directions of the error
//!
//! Neither answer is a correctness matter — the directive is advisory — so the
//! bias is stated rather than derived:
//!
//! - Towards [`IndexClass::Invariant`] for anything unrecognised, which loses a
//!   boost (the direction the loop-unroll analysis documents as benign).
//! - A load's value is [`IndexClass::Scattered`] as soon as its own address
//!   moves, because a loaded value carries no arithmetic relation to the
//!   induction variable even when the address is affine — that is precisely the
//!   gather `arr[other[i]]`.
//!
//! One assumption is inherited rather than proven: a local that is neither the
//! induction variable nor a [`LoopInductions`] follower is taken to move.
//! Proving otherwise needs a loop-invariance analysis this detector does not
//! run, and the assumption is the one the bare-`Local` test already made.
//!
//! # Two sets of inductions
//!
//! [`LoopInductions::class_of`] answers for the set it is asked of.
//! [`LoopInductions::own`] holds the loop's own variable only: the answer for a
//! pass that re-emits the index at another iteration, which can write
//! `variable + k` but cannot write the same for a second counter.
//! [`LoopInductions::of_loop`] also holds the counters the body steps in
//! lockstep, which is what a pass that merely reads the verdict wants.

use axle_hir::expr::{HirExpr, HirExprKind};

use super::induction::LoopInductions;

/// What an index expression does across the iterations of one loop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndexClass {
    /// Reads the same slot every iteration: a literal, a parameter, a field of
    /// something that does not move.
    Invariant,
    /// Walks the table in step with the induction variable — `i`, `i + 1`,
    /// `i * 4`, `i & 63`. Sequential, prefetched, vectorisable: unrolling it
    /// harder buys nothing the back end would not already do.
    Affine,
    /// Neither: the address of iteration `n + 1` is not derivable from the one
    /// at `n`. A gather (`arr[other[i]]`), a hash slot, a value threaded
    /// through another local.
    Scattered,
}

impl LoopInductions {
    /// The class of `index` inside the loop these inductions belong to: a
    /// local among them walks in order.
    ///
    /// The set decides the answer. A pass that re-emits the index at another
    /// iteration can substitute the loop's own variable and nothing else, so
    /// it asks [`LoopInductions::own`]; a pass that only reads the verdict
    /// asks [`LoopInductions::of_loop`], lockstep counters included.
    pub fn class_of(&self, index: &HirExpr) -> IndexClass {
        match &index.kind {
            // A local that is no induction is taken to move: proving it still
            // would need the loop-invariance analysis this module does not run.
            HirExprKind::Local(local) => match self.advances_with_loop(*local) {
                true => IndexClass::Affine,
                false => IndexClass::Scattered,
            },
            // Arithmetic composes: `i * 4 + 1` stays affine, `k + 1` stays
            // scattered. A width cast or a negation changes neither.
            HirExprKind::ArithBinary(binary) => self.class_of_both(&binary.lhs, &binary.rhs),
            HirExprKind::BitBinary(binary) => self.class_of_both(&binary.lhs, &binary.rhs),
            HirExprKind::Cast(cast) => self.class_of(&cast.expr),
            HirExprKind::Unary(unary) => self.class_of(&unary.operand),
            // Either arm may be the one taken, so the choice moves as the
            // worse of the two does.
            HirExprKind::Ternary(choice) => {
                self.class_of_both(&choice.then_expr, &choice.else_expr)
            }
            HirExprKind::NullCoalesce(coalesce) => self.class_of_both(&coalesce.lhs, &coalesce.rhs),
            // The loaded value, not the address: `seq[idx]` is scattered
            // although `idx` is affine.
            HirExprKind::Index(read) => self.class_of(&read.idx).loaded(),
            HirExprKind::Field(read) | HirExprKind::SafeField(read) => {
                self.class_of(&read.receiver).loaded()
            }
            // A call's result moves when what it is given moves. A call with
            // no argument reads as invariant: a missed boost, the benign
            // direction.
            HirExprKind::Call(call) => call
                .args
                .iter()
                .map(|argument| self.class_of(argument))
                .fold(IndexClass::Invariant, IndexClass::joined),
            // The shapes this module does not model, a parameter the body may
            // assign among them: each reads as invariant and forfeits a boost
            // where it could have claimed one.
            HirExprKind::Param(_)
            | HirExprKind::SelfExpr
            | HirExprKind::IntLiteral(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::StringLiteral(_)
            | HirExprKind::NullLiteral
            | HirExprKind::Global(_)
            | HirExprKind::ArrayLen(_)
            | HirExprKind::ScopedPath { .. }
            | HirExprKind::EnumCtor { .. }
            | HirExprKind::CmpBinary(_)
            | HirExprKind::LogicBinary(_)
            | HirExprKind::RangeBinary(_)
            | HirExprKind::StringConcat { .. }
            | HirExprKind::StackAlloc(_)
            | HirExprKind::ArenaAlloc(_)
            | HirExprKind::HeapAlloc(_)
            | HirExprKind::SharedAlloc(_)
            | HirExprKind::NewArray(_)
            | HirExprKind::StructInit(_)
            | HirExprKind::ArrayInit(_)
            | HirExprKind::HeapArrayInit { .. }
            | HirExprKind::ArrayRepeat { .. }
            | HirExprKind::ArrayConcat { .. }
            | HirExprKind::TupleInit(_)
            | HirExprKind::TupleAccess { .. }
            | HirExprKind::Block(_)
            | HirExprKind::Match(_)
            | HirExprKind::MatchType(_)
            | HirExprKind::Assign(_)
            | HirExprKind::Compound(_)
            | HirExprKind::IncDec(_)
            | HirExprKind::Deref(_)
            | HirExprKind::AddrOf(_)
            | HirExprKind::RefcountInc { .. }
            | HirExprKind::RefcountDec { .. }
            | HirExprKind::ShareOwned(_)
            | HirExprKind::TryUnwrapShared(_)
            | HirExprKind::Downgrade(_)
            | HirExprKind::UpgradeWeak(_)
            | HirExprKind::WeakDec(_)
            | HirExprKind::LayoutQuery(_)
            | HirExprKind::TypeCheck(_)
            | HirExprKind::Spawn(_)
            | HirExprKind::AsyncBlock(_)
            | HirExprKind::Await(_)
            | HirExprKind::HandleIsDone(_)
            | HirExprKind::HandleIsAlive(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_)
            | HirExprKind::Lambda(_)
            | HirExprKind::FnValue(_)
            | HirExprKind::Closure(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Prefetch(_)
            | HirExprKind::Error => IndexClass::Invariant,
        }
    }

    /// The class of an expression whose value depends on both operands.
    fn class_of_both(&self, lhs: &HirExpr, rhs: &HirExpr) -> IndexClass {
        self.class_of(lhs).joined(self.class_of(rhs))
    }
}

impl IndexClass {
    /// The class of an expression built from two operands of these classes:
    /// the one that moves least predictably wins.
    fn joined(self, other: IndexClass) -> IndexClass {
        match (self, other) {
            (IndexClass::Scattered, _) | (_, IndexClass::Scattered) => IndexClass::Scattered,
            (IndexClass::Affine, _) | (_, IndexClass::Affine) => IndexClass::Affine,
            (IndexClass::Invariant, IndexClass::Invariant) => IndexClass::Invariant,
        }
    }

    /// The class of a value loaded from an address of this class. Nothing
    /// relates one loaded element to the next, so only an address that does
    /// not move loads a value that does not.
    fn loaded(self) -> IndexClass {
        match self {
            IndexClass::Invariant => IndexClass::Invariant,
            IndexClass::Affine | IndexClass::Scattered => IndexClass::Scattered,
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::expr::{HirArithBinary, HirAssignExpr, HirBitBinary, HirIndexExpr, HirLValue};
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
    use axle_hir_core::ids::{HirNodeId, LocalId};
    use axle_hir_core::ops::{ArithOp, BitOp, CastKind};
    use axle_hir_core::stamp::Stamped;
    use axle_hir_core::ty::{HirType, ScalarSignedness};
    use axle_hir_core::verdict::{AccessBytes, BoundsCheckPolicy, HirLenSource, IndexSignedness};

    use axle_hir::expr::{HirArithBinary, HirAssignExpr, HirBitBinary, HirIndexExpr, HirLValue};
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

    use super::*;

    /// The class under the loop's own variable alone.
    fn classify(e: &HirExpr, induction: LocalId) -> IndexClass {
        LoopInductions::own(induction).class_of(e)
    }

    const IND: LocalId = LocalId(7);

    fn expr(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I64, kind)
    }

    fn local(id: u32) -> HirExpr {
        expr(HirExprKind::Local(LocalId::new(id)))
    }

    fn lit(n: i128) -> HirExpr {
        expr(HirExprKind::IntLiteral(n))
    }

    fn add(lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        expr(HirExprKind::ArithBinary(HirArithBinary {
            op: ArithOp::Add,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
            unified_ty: HirType::I64,
            signedness: ScalarSignedness::Signed,
            div: Default::default(),
            exactness: Default::default(),
        }))
    }

    fn bit_and(lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        expr(HirExprKind::BitBinary(HirBitBinary {
            signedness: Default::default(),
            op: BitOp::And,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
        }))
    }

    /// `table[idx]` as an expression — used here as an *index*, which is the
    /// composed form the classification exists for.
    fn read(table: u32, idx: HirExpr) -> HirExpr {
        expr(HirExprKind::Index(HirIndexExpr {
            receiver: Box::new(local(table)),
            idx: Box::new(idx),
            idx_signedness: IndexSignedness::Signed,
            check: Stamped::conservative(BoundsCheckPolicy::Checked),
            len_source: HirLenSource::Unknown,
            bytes: AccessBytes::default(),
        }))
    }

    #[test]
    fn test_classify_induction_local_is_affine() {
        assert_eq!(classify(&local(7), IND), IndexClass::Affine);
    }

    #[test]
    fn test_classify_other_local_is_scattered() {
        assert_eq!(classify(&local(3), IND), IndexClass::Scattered);
    }

    #[test]
    fn test_classify_literal_is_invariant() {
        assert_eq!(classify(&lit(3), IND), IndexClass::Invariant);
    }

    /// `i + 1` walks the table in order — the case a boost must not fire on.
    #[test]
    fn test_classify_induction_plus_constant_is_affine() {
        assert_eq!(classify(&add(local(7), lit(1)), IND), IndexClass::Affine);
    }

    /// `i & 63` wraps but still walks in order.
    #[test]
    fn test_classify_masked_induction_is_affine() {
        assert_eq!(
            classify(&bit_and(local(7), lit(63)), IND),
            IndexClass::Affine
        );
    }

    /// The composed index this classification was written for: `seq[i]` is
    /// affine *as an address* and scattered *as a value*.
    #[test]
    fn test_classify_load_at_affine_address_is_scattered() {
        assert_eq!(classify(&read(1, local(7)), IND), IndexClass::Scattered);
    }

    /// The k-mer shape: `seq[i] * 4 + seq[i + 1]` — arithmetic over two loaded
    /// values stays scattered.
    #[test]
    fn test_classify_arithmetic_over_loads_is_scattered() {
        let composed = add(read(1, local(7)), read(1, add(local(7), lit(1))));
        assert_eq!(classify(&composed, IND), IndexClass::Scattered);
    }

    /// A load through a fixed address is read once, so it does not scatter.
    #[test]
    fn test_classify_load_at_invariant_address_is_invariant() {
        assert_eq!(classify(&read(1, lit(0)), IND), IndexClass::Invariant);
    }

    /// A cast is transparent — `(i as i64)` is the shape every widened index
    /// carries.
    #[test]
    fn test_classify_cast_keeps_the_operand_class() {
        let widened = expr(HirExprKind::Cast(axle_hir::expr::HirCastExpr {
            expr: Box::new(local(7)),
            to: HirType::I64,
            kind: CastKind::IntWidening,
            signedness: ScalarSignedness::Signed,
            narrowing_fit: Default::default(),
        }));
        assert_eq!(classify(&widened, IND), IndexClass::Affine);
    }

    /// A hash slot: `h & self.mask` — one scattered operand carries the whole
    /// expression.
    #[test]
    fn test_classify_scattered_operand_dominates() {
        assert_eq!(
            classify(&bit_and(local(3), lit(63)), IND),
            IndexClass::Scattered
        );
    }

    /// `source = source + 3` beside the loop variable: reading `source + 1`
    /// walks in order for the loop's whole set, and is still a scatter for
    /// the loop's own variable alone, whose askers cannot re-emit a second
    /// counter.
    #[test]
    fn test_classify_following_counter_stepped_by_the_body_is_affine() {
        let stepped = HirStmt::new(
            HirStmtKind::Expression(expr(HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(3)),
                value: Box::new(add(local(3), lit(3))),
            }))),
            Span::dummy(),
        );
        let body = HirBlock::new(vec![stepped], Span::dummy());
        let inductions = LoopInductions::of_loop(IND, &body);
        let index = add(local(3), lit(1));
        assert_eq!(inductions.class_of(&index), IndexClass::Affine);
        assert_eq!(classify(&index, IND), IndexClass::Scattered);
    }

    /// A counter the body does not step stays a scatter; so does a load
    /// through one.
    #[test]
    fn test_classify_following_counter_the_body_does_not_step_is_scattered() {
        let inductions = LoopInductions::of_loop(IND, &HirBlock::new(vec![], Span::dummy()));
        let counter = local(3);
        let load = read(1, local(3));
        assert_eq!(inductions.class_of(&counter), IndexClass::Scattered);
        assert_eq!(inductions.class_of(&load), IndexClass::Scattered);
    }

    /// An unmodelled shape forfeits the boost rather than claiming one.
    #[test]
    fn test_classify_unmodelled_shape_is_invariant() {
        assert_eq!(
            classify(&expr(HirExprKind::BoolLiteral(true)), IND),
            IndexClass::Invariant
        );
    }
}
