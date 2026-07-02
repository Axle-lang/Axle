//! Type substitution inside a generic-class method body.
//!
//! Rewrites the types every `HirExpr` / `HirStmt` carries:
//!
//!   - `TypeParam(i)` → `args[i]`
//!   - `User(template_id)` → `User(instance_id)`
//!
//! Used by [`super::method_clone::clone_method_for_instance`] to produce a
//! concrete-typed body per generic-class instantiation (`class Box<T> { fn
//! get() : T { ... } }`). The exhaustive type/id-rewriting walk is the
//! shared [`axle_hir::HirTypeIdRewrite`]; this configures it with the
//! substitution maps and runs the `match type` fold prepass first.

use axle_hir::visitor::HirVisitMut;
use axle_hir::{
    FunctionId, HirBlock, HirType, HirTypeIdRewrite, NodeIdAllocator, StringId, TypeId,
};

use super::match_type_fold::{FoldMatchTypes, MatchTypeInstFailure};
use super::subst::{remap_user_id, substitute};

/// Combined `TypeParam → args[i]` and `User(template) → User(instance)`
/// rewriter over a whole method body. Collapses now-concrete `match type`
/// nodes (fold prepass), then rewrites embedded types/ids and mints fresh
/// node ids so the cloned subtree owns a unique id range.
pub(super) struct BodySubstituter<'a> {
    pub(super) args: &'a [HirType],
    pub(super) template_id: TypeId,
    pub(super) instance_id: TypeId,
    /// Mints fresh `HirNodeId`s for the cloned subtree. Caller seeds it from
    /// the lowering-phase counter (`ctx.next_hir_node_id()`) and reads the
    /// high-water mark back after the walk.
    pub(super) ids: &'a mut NodeIdAllocator,
    /// `match type` resolutions that failed at this instantiation, drained
    /// into `ctx.err` by the caller (this type cannot reach the sink).
    pub(super) failures: Vec<MatchTypeInstFailure>,
}

impl<'a> BodySubstituter<'a> {
    /// Apply both substitutions (`TypeParam(i) → args[i]` and
    /// `User(template_id) → User(instance_id)`) to a single type. Exposed to
    /// `method_clone` so it can rewrite the per-function annotations
    /// (`HirLocal.ty`) that the HIR-visitor walk doesn't reach.
    pub(super) fn rewrite_ty(&self, ty: &HirType) -> HirType {
        remap_user_id(
            &substitute(ty, self.args),
            self.template_id,
            self.instance_id,
        )
    }

    /// Substitute a whole method body in place: fold now-concrete `match
    /// type` nodes, then run the shared type/id rewrite.
    ///
    /// A `template → instance` retarget IS the rewrite's `map_tid`; there is
    /// no function / string remap (those ids are invariant across a
    /// per-instance substitution), so `map_fid` / `map_sid` are identity.
    /// `rewrite_match_arms` is `false`: a `match type` that *survived* the
    /// fold (abstract scrutinee) keeps its arm patterns generic for a later
    /// per-arm resolution — only its scrutinee is substituted.
    pub(super) fn run(&mut self, body: &mut HirBlock) {
        let args = self.args;
        let template = self.template_id;
        let instance = self.instance_id;
        let map_ty = move |ty: &HirType| remap_user_id(&substitute(ty, args), template, instance);

        // Fold match types first — non-mutating except the arm splice, so an
        // equivalent prepass to the previous interleaved fold.
        {
            let mut folder = FoldMatchTypes {
                rewrite_ty: &map_ty,
                failures: &mut self.failures,
            };
            folder.visit_block(body);
        }

        let map_tid = move |id: TypeId| if id == template { instance } else { id };
        let id_fid = |f: FunctionId| f;
        let id_sid = |s: StringId| s;
        let mut rw = HirTypeIdRewrite {
            ids: &mut *self.ids,
            map_tid: &map_tid,
            map_ty: &map_ty,
            map_fid: &id_fid,
            map_sid: &id_sid,
            rewrite_match_arms: false,
        };
        rw.visit_block(body);
    }
}
