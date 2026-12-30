//! Re-specialisation of generic free-function calls inside a body whose type
//! parameters were just substituted.
//!
//! Entry: a body [`BodySubstituter`](super::body_subst::BodySubstituter) has
//! rewritten with `args`, so every type it carries is expressed in the
//! instance's terms. Exit: no `Call` in it targets a function that still
//! carries `type_params`.
//!
//! A generic free function called from a *template* body with the template's
//! own parameter — `class Wrap<U> { fn tell(self) { describe(self.value) } }`
//! — is monomorphised at lowering on an argument that is still abstract:
//! `describe` at `T = U`. That copy is typed in the caller's parameter space,
//! which is what makes it substitutable later, and it keeps its
//! `type_params` so codegen skips it like the template it was cut from
//! (`hir_analyses::template_body`). It is not a body that can run. When
//! `Wrap<i32>` is instantiated, the call's argument types become concrete but
//! its target does not follow on its own; this walk cuts the concrete copy
//! and retargets the call, so the instance calls a function codegen emits.
//!
//! The exit invariant holds only when `args` are themselves concrete, which
//! the caller guarantees (`method_clone` runs this on an instance's
//! substitution). A copy the substitution leaves abstract keeps its
//! `type_params` (`free_fn::instantiate` reads that off the result), so the
//! failure direction is a body codegen skips, never one it emits with a hole.

use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind};
use axle_hir::stmt::HirBlock;
use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};

use super::free_fn;
use crate::hir_builder::ctx::LowerCtx;

/// Retarget every call in `body` whose callee still carries `type_params` to
/// its specialisation under `args` — the substitution the body itself was
/// just rewritten with, so the callee's parameter space is the body's.
pub(super) fn run(ctx: &mut LowerCtx, body: &mut HirBlock, args: &[HirType]) {
    let mut walk = Respecialise { ctx, args };
    walk.visit_block(body);
}

struct Respecialise<'a> {
    ctx: &'a mut LowerCtx,
    args: &'a [HirType],
}

impl HirVisitMut for Respecialise<'_> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        walk_hir_expr_mut(self, expr);
        let HirExprKind::Call(call) = &mut expr.kind else {
            return;
        };
        let HirCallTarget::Function(fid) = call.target else {
            return;
        };
        let still_generic = self
            .ctx
            .program
            .try_function(fid)
            .is_some_and(|f| !f.type_params.is_empty());
        if still_generic {
            call.target =
                HirCallTarget::Function(free_fn::instantiate(self.ctx, fid, self.args, expr.span));
        }
    }
}
