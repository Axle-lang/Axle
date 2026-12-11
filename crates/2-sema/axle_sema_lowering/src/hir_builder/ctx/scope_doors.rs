//! The balanced scope doors of [`LowerCtx`] — every push/pop pair the AST→HIR
//! walk opens around a nested construct.
//!
//! Pipeline role: lowering a block, a guarded branch or an `unsafe` region
//! means entering a frame and leaving it again, and each of the four frames
//! (`scope`, `bounds_scope`, `null_scope`, `type_scope`) plus the `unsafe`
//! depth has to be popped in the reverse of the order it was pushed.
//!
//! Entry/exit invariant: a caller that goes through one of these helpers
//! cannot get the pairing wrong, and a new frame is added here once rather
//! than at every `if` / `while` / `for` site. Each is balanced for the normal
//! return path only: `f` returns by value and production code never panics
//! (CONV-023), so the pops always run. None is a `Drop` guard — a panic inside
//! `f` would skip them, and `begin_function` is what clears the per-function
//! state for the next function regardless.

use axle_hir::expr::HirExpr;

use super::lower_ctx::LowerCtx;
use crate::hir_builder::null_scope::NullKey;

/// Which side of a condition a lowered region runs on.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Guard {
    /// The condition is true: the `then` side, a loop body.
    Holds,
    /// The condition is false: the `else` side.
    Fails,
}

impl LowerCtx {
    /// Run `f` inside a fresh lexical scope: all four frames pushed on the way
    /// in, popped in reverse on the way out.
    ///
    /// The single push/pop point for every nested-scope lowering site — block,
    /// `if`, `while` / `do while`, `for`, `for of` / `for in`, try-resources,
    /// lambda, match arm, catch.
    pub(crate) fn with_scope<R>(&mut self, f: impl FnOnce(&mut LowerCtx) -> R) -> R {
        self.fn_ctx.scope.push();
        self.fn_ctx.bounds_scope.push();
        self.fn_ctx.null_scope.push();
        self.fn_ctx.type_scope.push();
        let r = f(self);
        self.fn_ctx.type_scope.pop();
        self.fn_ctx.null_scope.pop();
        self.fn_ctx.bounds_scope.pop();
        self.fn_ctx.scope.pop();
        r
    }

    /// Run `f` with `cond` narrowed into fresh bounds / null / type
    /// frames, then restore them. [`Guard::Fails`] propagates the
    /// negation of the condition (the `else` side / a `!cond` guard).
    ///
    /// Unlike [`Self::with_scope`], this pushes only the three *narrowing*
    /// frames (`bounds_scope`, `null_scope`, `type_scope`) and leaves the
    /// lexical `scope` frame to the inner block: every caller wraps a
    /// `block::convert`, which opens its own through [`Self::with_scope`], so a
    /// second frame here would be redundant.
    pub(crate) fn with_narrowed_guard<R>(
        &mut self,
        cond: &HirExpr,
        guard: Guard,
        f: impl FnOnce(&mut LowerCtx) -> R,
    ) -> R {
        use crate::hir_builder::bounds::propagate;
        use crate::hir_builder::{null_propagate, type_propagate};

        self.fn_ctx.bounds_scope.push();
        self.fn_ctx.null_scope.push();
        self.fn_ctx.type_scope.push();
        if guard == Guard::Fails {
            propagate::propagate_from_negated_condition(cond, &mut self.fn_ctx.bounds_scope);
            null_propagate::propagate_from_negated_condition(cond, &mut self.fn_ctx.null_scope);
            type_propagate::propagate_from_negated_condition(cond, &mut self.fn_ctx.type_scope);
        } else {
            propagate::propagate_from_condition(cond, &mut self.fn_ctx.bounds_scope);
            null_propagate::propagate_from_condition(cond, &mut self.fn_ctx.null_scope);
            type_propagate::propagate_from_condition(cond, &mut self.fn_ctx.type_scope);
        }
        let r = f(self);
        self.fn_ctx.type_scope.pop();
        self.fn_ctx.null_scope.pop();
        self.fn_ctx.bounds_scope.pop();
        r
    }

    /// Run `f` with `key` proven non-null in a fresh narrowing frame.
    ///
    /// The single-binding sibling of [`Self::with_narrowed_guard`]: that one
    /// reads a condition the source wrote, this one records a proof the
    /// *desugar* holds — the `?.` guard builds its member only on the branch
    /// where the receiver's temp is known non-null, and says so here.
    ///
    /// Recording it as a narrowing rather than by handing the member builder a
    /// pre-peeled type is the load-bearing part: a read of the binding then
    /// takes the ordinary narrowed path, which peels a `T | null` by emitting
    /// a `CastKind::NullableUnwrap` — the only reading that reaches past the
    /// present-flag of a tagged `{ i1, T }` pair.
    pub(crate) fn with_proven_non_null<R>(
        &mut self,
        key: NullKey,
        f: impl FnOnce(&mut LowerCtx) -> R,
    ) -> R {
        self.fn_ctx.null_scope.push();
        self.fn_ctx.null_scope.mark_non_null(key);
        let r = f(self);
        self.fn_ctx.null_scope.pop();
        r
    }

    /// `true` when lowering inside an `unsafe { … }` block — the only
    /// context where raw-pointer operations (deref of `ptr<T>`,
    /// `i64 ↔ ptr` casts) are accepted. Read by the raw-op gates in
    /// `expr::coerce::type_ops` and `expr::access_grp`.
    pub(crate) fn in_unsafe(&self) -> bool {
        self.fn_ctx.unsafe_depth > 0
    }

    /// Run `f` with the `unsafe` nesting depth bumped by one, then restore it.
    pub(crate) fn with_unsafe<R>(&mut self, f: impl FnOnce(&mut LowerCtx) -> R) -> R {
        self.fn_ctx.unsafe_depth += 1;
        let r = f(self);
        self.fn_ctx.unsafe_depth -= 1;
        r
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::LocalId;
    use axle_hir_core::ops::CmpOp;
    use axle_hir_core::ty::{HirType, ScalarSignedness};

    use axle_hir::expr::HirExprKind;

    use super::*;
    use crate::hir_builder::bounds::PlaceKey;

    /// The `unsafe` gate state: `with_unsafe` raises the depth (so the
    /// raw-pointer ops are accepted), nests, and restores it on exit.
    #[test]
    fn with_unsafe_raises_and_restores_depth() {
        let mut ctx = LowerCtx::new();
        assert!(!ctx.in_unsafe());
        ctx.with_unsafe(|ctx| {
            assert!(ctx.in_unsafe());
            ctx.with_unsafe(|ctx| assert!(ctx.in_unsafe()));
            assert!(
                ctx.in_unsafe(),
                "outer unsafe still active after nested pop"
            );
        });
        assert!(!ctx.in_unsafe(), "depth restored to zero on exit");
    }

    // --- with_narrowed_guard ---------------------------------------
    //
    // These pin the iso-semantic contract the helper extracted from four manual
    // `if` / `while` / `for` sites: open fresh bounds/null/type frames, propagate the
    // (optionally negated) condition, run the closure, pop all three — leaving `scope` untouched.

    /// Build `local <op> literal` as a comparison `HirExpr`, using the
    /// carrier's own node-id allocator so the node is well-formed.
    fn cmp(ctx: &mut LowerCtx, id: LocalId, op: CmpOp, n: i128) -> HirExpr {
        let lhs = ctx.make_expr(Span::dummy(), HirType::I64, HirExprKind::Local(id));
        let rhs = ctx.make_expr(Span::dummy(), HirType::I64, HirExprKind::IntLiteral(n));
        ctx.make_expr(
            Span::dummy(),
            HirType::Bool,
            HirExprKind::CmpBinary(axle_hir::expr::HirCmpBinary {
                signedness: ScalarSignedness::default(),
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                unified_ty: HirType::I64,
            }),
        )
    }

    /// `i < 10` narrows the bounds frame to `hi == 10` *inside* the
    /// closure, and the narrowing is gone after the guard pops.
    #[test]
    fn with_narrowed_guard_narrows_then_restores_bounds() {
        let mut ctx = LowerCtx::new();
        let id = LocalId::new(0);
        let cond = cmp(&mut ctx, id, CmpOp::Less, 10);

        assert!(ctx
            .fn_ctx
            .bounds_scope
            .range_of(PlaceKey::local(id))
            .is_none());
        ctx.with_narrowed_guard(&cond, Guard::Holds, |ctx| {
            let r = ctx
                .fn_ctx
                .bounds_scope
                .range_of(PlaceKey::local(id))
                .expect("guard propagated a range for the local");
            assert_eq!(r.hi, Some(10), "`i < 10` tightens the upper bound");
        });
        assert!(
            ctx.fn_ctx
                .bounds_scope
                .range_of(PlaceKey::local(id))
                .is_none(),
            "narrowing must not leak into the parent frame"
        );
    }

    /// The negated path mirrors the manual else-branch: `!(i < 10)`
    /// propagates `i >= 10`, i.e. a *lower* bound of 10.
    #[test]
    fn with_narrowed_guard_negated_propagates_negation() {
        let mut ctx = LowerCtx::new();
        let id = LocalId::new(0);
        let cond = cmp(&mut ctx, id, CmpOp::Less, 10);

        ctx.with_narrowed_guard(&cond, Guard::Fails, |ctx| {
            let r = ctx
                .fn_ctx
                .bounds_scope
                .range_of(PlaceKey::local(id))
                .expect("negated guard propagated a range for the local");
            assert_eq!(r.lo, Some(10), "`!(i < 10)` tightens the lower bound");
        });
    }

    /// All three narrowing frames are pushed inside the guard and
    /// balanced on exit. The helper deliberately does not touch the
    /// lexical `scope` frame (left to the inner block), so only the
    /// three narrowing scopes are asserted here.
    #[test]
    fn with_narrowed_guard_balances_all_three_frames() {
        let mut ctx = LowerCtx::new();
        let id = LocalId::new(0);
        let cond = cmp(&mut ctx, id, CmpOp::Less, 10);

        let bounds_before = ctx.fn_ctx.bounds_scope.frame_count();
        let null_before = ctx.fn_ctx.null_scope.frame_count();
        let type_before = ctx.fn_ctx.type_scope.frame_count();

        ctx.with_narrowed_guard(&cond, Guard::Holds, |ctx| {
            assert_eq!(
                ctx.fn_ctx.bounds_scope.frame_count(),
                bounds_before + 1,
                "a fresh bounds frame is pushed inside the guard"
            );
            assert_eq!(ctx.fn_ctx.null_scope.frame_count(), null_before + 1);
            assert_eq!(ctx.fn_ctx.type_scope.frame_count(), type_before + 1);
        });

        assert_eq!(ctx.fn_ctx.bounds_scope.frame_count(), bounds_before);
        assert_eq!(ctx.fn_ctx.null_scope.frame_count(), null_before);
        assert_eq!(ctx.fn_ctx.type_scope.frame_count(), type_before);
    }
}
