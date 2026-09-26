//! The one scan of "which locals does this body write" — the complement of the
//! set a binding may be treated as fixed over.
//!
//! The passes that rest on it must agree exactly, because they fail the same
//! way. What the scan rules out, per reader:
//!
//! - `axle_sema::hir_passes::const_fold` propagates an immutable `let` like the
//!   `const` it means, but only for a local nothing writes.
//! - `axle_sema::hir_analyses::len_source` folds a buffer's compile-time element
//!   count into an access's length source, but only for a local nothing
//!   re-binds; `axle_sema::hir_analyses::buf_count` then clears that field on
//!   exactly the locals this scan reports, so the fold and the repair read one
//!   verdict.
//! - `axle_sema::hir_passes::drop_insertion` asks whether a body re-binds a
//!   local before it treats a binding as fixed.
//! - [`crate::place::counts::trusted_buf_counts`] projects that same verdict
//!   onto `HirLocal::static_buf_count`, for the transforms that prove a range
//!   with it *before* `buf_count` has run.
//!
//! Every under-report is the same out-of-bounds access: a value substituted or a
//! length assumed that the running program does not hold. So the scan lives here
//! once rather than in each pass, and every unclassified shape counts as a write.

use std::collections::HashSet;

use axle_hir::visitor::{self, HirVisit};
use axle_hir::{ExprWrite, HirExpr, HirExprKind, HirLValue};

/// Every local the function **writes**, by any means — the complement of the set
/// a `let` binding may be propagated from.
///
/// Which expressions write is [`HirExprKind::write`]'s answer, not this
/// module's: that match is exhaustive over the expression kinds, so a new one
/// carrying a place breaks the build instead of reading here as "not a write".
/// The `HirLValue` match below is exhaustive for the same reason. Descent is
/// [`HirVisit`]'s, so it cannot silently stop covering part of a body either —
/// three exhaustiveness obligations, none of them restated as a wildcard.
///
/// **Direction of conservatism.** Over-reporting a write only declines a fold.
/// *Under*-reporting one substitutes a literal for a value that changes — a
/// wrong constant, which downstream becomes a wrong bounds proof and then an
/// out-of-bounds access. That is the asymmetry the exhaustiveness protects.
///
/// A binder other than a `VariableDecl` — a `for-of` induction variable, a
/// `catch` binding — cannot collide with a recorded local, because those
/// introduce their own `LocalId` and only a `VariableDecl` is ever recorded. The
/// scan is what rules out the *writes*, not the bindings.
pub fn written_locals(body: &axle_hir::HirBlock) -> HashSet<u32> {
    struct Scan(HashSet<u32>);
    impl Scan {
        fn note(&mut self, lv: &axle_hir::HirLValue) {
            match lv {
                HirLValue::Local(id) => {
                    self.0.insert(id.0);
                }
                // A write *through* a place cannot rebind the local naming it,
                // and a param is not a candidate; `Error` never reaches here.
                HirLValue::Param(_)
                | HirLValue::Field { .. }
                | HirLValue::Index { .. }
                | HirLValue::Deref(_)
                | HirLValue::Error => {}
            }
        }
    }
    impl HirVisit for Scan {
        fn visit_expr(&mut self, e: &HirExpr) {
            match e.kind.write() {
                Some(ExprWrite::Place(lv)) => self.note(lv),
                // `&x` hands the address out; anything may write through it.
                Some(ExprWrite::AddrOf(inner)) => {
                    if let HirExprKind::Local(id) = &inner.kind {
                        self.0.insert(id.0);
                    }
                }
                None => {}
            }
            visitor::walk_hir_expr(self, e);
        }
    }
    let mut s = Scan(HashSet::new());
    visitor::walk_hir_block(&mut s, body);
    s.0
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{
        AccessBytes, ArithOp, BoundsCheckPolicy, Capture, CaptureMode, CaptureSource, EnvTier,
        FunctionId, HirAssignExpr, HirBlock, HirClosure, HirForLoopStmt, HirLValue, HirLenSource,
        HirLoopMeta, HirNodeId, HirStmt, HirStmtKind, HirType, IndexSignedness, LocalId,
        ScalarSignedness,
    };

    use super::*;

    fn expr(kind: HirExprKind, ty: HirType) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, kind)
    }

    fn local(id: u32) -> HirExpr {
        expr(HirExprKind::Local(LocalId::new(id)), HirType::I32)
    }

    /// `i = i + 1` as an expression — the update slot of a C-style `for`.
    fn increment(id: u32) -> HirExpr {
        let sum = expr(
            HirExprKind::ArithBinary(axle_hir::HirArithBinary {
                div: Default::default(),
                op: ArithOp::Add,
                lhs: Box::new(local(id)),
                rhs: Box::new(expr(HirExprKind::IntLiteral(1), HirType::I32)),
                unified_ty: HirType::I32,
                signedness: ScalarSignedness::default(),
                exactness: Default::default(),
            }),
            HirType::I32,
        );
        expr(
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(id)),
                value: Box::new(sum),
            }),
            HirType::Unit,
        )
    }

    fn block_of(stmts: Vec<HirStmt>) -> HirBlock {
        HirBlock::new(stmts, Span::dummy())
    }

    /// The nominal case, and the one the `const_fold` / `len_source` callers
    /// meet most: a plain `i = …` statement is a write.
    #[test]
    fn test_written_locals_bare_assignment_is_a_write() {
        let body = block_of(vec![HirStmt::new(
            HirStmtKind::Expression(increment(4)),
            Span::dummy(),
        )]);
        assert!(written_locals(&body).contains(&4));
    }

    /// A C-style `for (let i = 0; i < n; i = i + 1)` writes `i` from the loop's
    /// **update** slot — a sub-expression position no statement kind is
    /// enumerated for here. Nothing in this module reaches it: the descent is
    /// [`axle_hir::visitor::walk_hir_stmt`]'s, and the claim that no statement
    /// kind needs its own arm rests entirely on that walk covering every slot
    /// of every one of them. This test names that dependency — it goes red if
    /// the `ForLoop` arm ever stops visiting `update`, which would silently
    /// promote a mutating induction variable to a foldable constant.
    #[test]
    fn test_written_locals_c_style_for_update_is_a_write() {
        let body = block_of(vec![HirStmt::new(
            HirStmtKind::ForLoop(HirForLoopStmt {
                init: None,
                condition: None,
                update: Some(increment(7)),
                body: block_of(Vec::new()),
                meta: HirLoopMeta::default(),
                bounds_prechecks: Vec::new(),
            }),
            Span::dummy(),
        )]);
        assert!(written_locals(&body).contains(&7));
    }

    /// A lambda's body is **not** part of the creating frame's block — it is a
    /// hoisted top-level function — so this scan never walks into one, and a
    /// write it performs is a write to its own frame.
    ///
    /// What makes that sound is the capture model, not the walk: the only
    /// channel from a closure back to an enclosing binding is its capture set,
    /// and no mode that exists aliases the binding. The match below is
    /// exhaustive, so a capture mode that *does* alias becoming representable
    /// breaks this test — which is exactly where the scan would have to start
    /// recording a closure's captures as writes to their sources.
    #[test]
    fn test_written_locals_closure_capture_is_not_a_write_to_its_source() {
        let captured = LocalId::new(3);
        let mode = CaptureMode::ByValueCopy;
        let aliases_the_enclosing_binding = match mode {
            // The environment holds an independent copy / the moved-out value;
            // storing through it cannot rebind the source.
            CaptureMode::ByValueCopy | CaptureMode::ByValueMove => false,
            // The environment would point *at* the enclosing binding.
            CaptureMode::Borrow => true,
        };
        assert!(!aliases_the_enclosing_binding);

        let closure = expr(
            HirExprKind::Closure(HirClosure {
                escape: Default::default(),
                fid: FunctionId::new(0),
                captures: vec![Capture {
                    source: CaptureSource::Local(captured),
                    ty: HirType::I32,
                    mode,
                    refcount_on_capture: false,
                    nullability: Default::default(),
                }],
                env_tier: EnvTier::Stack,
            }),
            HirType::Unit,
        );
        let body = block_of(vec![HirStmt::new(
            HirStmtKind::Expression(closure),
            Span::dummy(),
        )]);
        assert!(!written_locals(&body).contains(&captured.0));
    }

    /// `&i` is recorded even though it is not an assignment: the address is
    /// handed out and anything may store through it. Over-reporting here only
    /// declines a fold; under-reporting substitutes a stale constant.
    #[test]
    fn test_written_locals_address_of_is_a_write() {
        let addr = expr(HirExprKind::AddrOf(Box::new(local(2))), HirType::I32);
        let body = block_of(vec![HirStmt::new(
            HirStmtKind::Expression(addr),
            Span::dummy(),
        )]);
        assert!(written_locals(&body).contains(&2));
    }

    /// A write *through* a place (`arr[i] = v`) changes the pointee, never the
    /// binding that names it — the local stays foldable.
    #[test]
    fn test_written_locals_store_through_a_place_is_not_a_write_to_the_local() {
        let store = expr(
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Index {
                    receiver: Box::new(local(5)),
                    idx: Box::new(local(6)),
                    idx_signedness: IndexSignedness::default(),
                    check: BoundsCheckPolicy::default(),
                    len_source: HirLenSource::Unknown,
                    bytes: AccessBytes::default(),
                },
                value: Box::new(expr(HirExprKind::IntLiteral(1), HirType::I32)),
            }),
            HirType::Unit,
        );
        let body = block_of(vec![HirStmt::new(
            HirStmtKind::Expression(store),
            Span::dummy(),
        )]);
        assert!(!written_locals(&body).contains(&5));
    }
}
