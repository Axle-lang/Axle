//! The two `HirVisitMut` walkers that rewrite a reconstructed generic
//! stdlib body in place.
//!
//! - [`StdlibBodyRemapper`] translates every stdlib-build id the carried
//!   body holds (`TypeId` / `FunctionId` / `StringId`) into the user
//!   program through the prepared name maps, and mints a fresh `HirNodeId`
//!   per node. Unlike [`super::instantiate::body_subst::BodySubstituter`]
//!   it does **not** substitute `TypeParam` or resolve `match type` — the
//!   template stays generic; per-instantiation substitution happens later.
//!
//! - [`MethodSlotRemapper`] retargets self-class `Method` call-target
//!   *slots* once the user method table is final (the ctor shifts them).
//!
//! Both walkers are **exhaustive** (no `_` arm) over every payload that can
//! carry an id: a new `HirExprKind` / `HirStmtKind` / `HirPattern` /
//! `HirCallTarget` variant breaks compilation here so its remap is
//! considered (CONV-003/028). The read-only build-side collector
//! (`axle_stdlib::build_modules::metadata::BodyRefCollector`) enumerates
//! the **same** set — the two must stay in lockstep or the name table goes
//! incomplete and a stdlib id leaks into the user program (silent IR
//! corruption, CONV-001).

use std::collections::HashMap;

use super::instantiate::map_user_ids;
use axle_hir::expr::HirLValue;
use axle_hir::stmt::{ArrayElementCleanup, HirCatchClause, HirResourceDecl, HirStmtKind};
use axle_hir::visitor::HirVisitMut;
use axle_hir::{
    FunctionId, HirCallTarget, HirExpr, HirExprKind, HirMatchArm, HirMatchTypePattern, HirPattern,
    HirStmt, HirType, MethodId, NodeIdAllocator, StringId, TypeId,
};

/// Walks a deserialised template body, translating every stdlib-relative
/// id into the user program through the prepared name maps.
pub(super) struct StdlibBodyRemapper<'a> {
    pub(super) type_map: &'a HashMap<TypeId, TypeId>,
    pub(super) fn_map: &'a HashMap<FunctionId, FunctionId>,
    pub(super) string_map: &'a HashMap<StringId, StringId>,
    pub(super) ids: &'a mut NodeIdAllocator,
}

impl<'a> StdlibBodyRemapper<'a> {
    fn map_tid(&self, id: TypeId) -> TypeId {
        self.type_map.get(&id).copied().unwrap_or(id)
    }

    fn map_tid_opt(&self, id: &mut Option<TypeId>) {
        if let Some(c) = id {
            *c = self.map_tid(*c);
        }
    }

    fn map_fid(&self, id: &mut FunctionId) {
        if let Some(m) = self.fn_map.get(id) {
            *id = *m;
        }
    }

    fn rewrite_ty(&self, ty: &HirType) -> HirType {
        map_user_ids(ty, &|id| self.map_tid(id))
    }

    /// The per-slot dtor cleanup of a `FreeArray` carries the element
    /// class id (when the element owns a destructor) — retarget it too.
    fn remap_array_cleanup(&self, cleanup: &mut ArrayElementCleanup) {
        match cleanup {
            ArrayElementCleanup::RefcountDec(Some(t)) | ArrayElementCleanup::DtorThenFree(t) => {
                *t = self.map_tid(*t)
            }
            // `FreeString` carries no class id (a bare `string`), so there is
            // nothing to retarget.
            ArrayElementCleanup::RefcountDec(None)
            | ArrayElementCleanup::None
            | ArrayElementCleanup::FreeString => {}
        }
    }

    /// A destructuring pattern carries the class / enum id codegen GEPs
    /// against. Recurse through nested (`Or`, `Struct` sub-) patterns.
    fn remap_pattern(&self, pattern: &mut HirPattern) {
        match pattern {
            HirPattern::Struct { class_id, fields } => {
                *class_id = self.map_tid(*class_id);
                for (_, sub) in fields {
                    self.remap_pattern(sub);
                }
            }
            HirPattern::EnumVariant { enum_ty, .. } => *enum_ty = self.map_tid(*enum_ty),
            HirPattern::Or(subs) => subs.iter_mut().for_each(|s| self.remap_pattern(s)),
            // No embedded id; the `IntRange` / `ConstEq` expressions are
            // reached by the descent walk's `visit_expr`.
            HirPattern::Wildcard
            | HirPattern::Binding(_)
            | HirPattern::IntLiteral(_)
            | HirPattern::BoolLiteral(_)
            | HirPattern::CharLiteral(_)
            | HirPattern::NullLiteral
            | HirPattern::IntRange { .. }
            | HirPattern::ConstEq { .. }
            | HirPattern::Unsupported(_) => {}
        }
    }
}

impl<'a> HirVisitMut for StdlibBodyRemapper<'a> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        expr.id = self.ids.fresh();
        expr.ty = self.rewrite_ty(&expr.ty);
        // Exhaustive (no `_`): the embedded annotations below are the ones
        // the descent walk can't reach (`expr.ty` above covers the node's
        // own type; sub-expressions are reached by `walk_hir_expr_mut`).
        match &mut expr.kind {
            HirExprKind::Field(f) | HirExprKind::SafeField(f) => f.origin = self.map_tid(f.origin),
            HirExprKind::HeapAlloc(a)
            | HirExprKind::StackAlloc(a)
            | HirExprKind::SharedAlloc(a) => a.ty = self.map_tid(a.ty),
            HirExprKind::ArenaAlloc(a) => a.ty = self.map_tid(a.ty),
            HirExprKind::StructInit(s) => s.ty = self.map_tid(s.ty),
            HirExprKind::MallocArray(m) => m.elem = self.rewrite_ty(&m.elem),
            HirExprKind::CmpBinary(c) => c.unified_ty = self.rewrite_ty(&c.unified_ty),
            HirExprKind::EnumCtor { enum_ty, .. } => *enum_ty = self.map_tid(*enum_ty),
            HirExprKind::ScopedPath { namespace, .. } => *namespace = self.map_tid(*namespace),
            HirExprKind::Cast(c) => c.to = self.rewrite_ty(&c.to),
            HirExprKind::TypeCheck(t) => t.against = self.map_tid(t.against),
            // The interned id indexes the stdlib build's string table —
            // remap to the re-interned user id (see `build_string_map`).
            HirExprKind::StringLiteral(sid) => {
                if let Some(mapped) = self.string_map.get(sid) {
                    *sid = *mapped;
                }
            }
            HirExprKind::MatchType(mt) => {
                mt.scrutinee_ty = self.rewrite_ty(&mt.scrutinee_ty);
                for arm in &mut mt.arms {
                    if let HirMatchTypePattern::Exact(p) = &mut arm.pattern {
                        *p = self.rewrite_ty(p);
                    }
                }
            }
            // A refcount inc/dec on a stored owned/`Shared` value carries
            // the class id codegen needs for the destructor lookup.
            HirExprKind::RefcountInc { class_id, .. }
            | HirExprKind::RefcountDec { class_id, .. } => self.map_tid_opt(class_id),
            // `CoroCreate` carries its synthesised frame class + resume fn.
            HirExprKind::CoroCreate(cc) => {
                cc.frame_type = self.map_tid(cc.frame_type);
                self.map_fid(&mut cc.resume);
            }
            // The remaining variants embed no `TypeId` / `HirType` beyond
            // `expr.ty` and their sub-expressions.
            HirExprKind::IntLiteral(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::NullLiteral
            | HirExprKind::Local(_)
            | HirExprKind::Param(_)
            | HirExprKind::Global(_)
            | HirExprKind::Index(_)
            | HirExprKind::This
            | HirExprKind::ArithBinary(_)
            | HirExprKind::LogicBinary(_)
            | HirExprKind::BitBinary(_)
            | HirExprKind::RangeBinary(_)
            | HirExprKind::StringConcat { .. }
            | HirExprKind::Unary(_)
            | HirExprKind::Call(_)
            | HirExprKind::ArrayInit(_)
            | HirExprKind::ArrayRepeat { .. }
            | HirExprKind::TupleInit(_)
            | HirExprKind::TupleAccess { .. }
            | HirExprKind::Block(_)
            | HirExprKind::Ternary(_)
            | HirExprKind::Match(_)
            | HirExprKind::NullCoalesce(_)
            | HirExprKind::Assign(_)
            | HirExprKind::Compound(_)
            | HirExprKind::IncDec(_)
            | HirExprKind::Deref(_)
            | HirExprKind::AddrOf(_)
            | HirExprKind::ShareOwned(_)
            | HirExprKind::TryUnwrapShared(_)
            | HirExprKind::Downgrade(_)
            | HirExprKind::UpgradeWeak(_)
            | HirExprKind::WeakDec(_)
            | HirExprKind::Spawn(_)
            | HirExprKind::AsyncBlock(_)
            | HirExprKind::Await(_)
            | HirExprKind::TaskIsAlive(_)
            | HirExprKind::FutureIsDone(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::Lambda(_)
            | HirExprKind::Error => {}
        }
        axle_hir::visitor::walk_hir_expr_mut(self, expr);
    }

    fn visit_stmt(&mut self, stmt: &mut HirStmt) {
        // Exhaustive: a compiler-inserted cleanup statement carries the
        // class / enum id of the value it tears down. Sub-expressions are
        // reached by `walk_hir_stmt_mut`.
        match &mut stmt.kind {
            HirStmtKind::VariableDecl(d) => d.ty = self.rewrite_ty(&d.ty),
            HirStmtKind::StackDtor { class, .. } => *class = self.map_tid(*class),
            HirStmtKind::DropOwnedObject { class_id, .. } => self.map_tid_opt(class_id),
            HirStmtKind::DropEnumPayload { enum_ty, .. } => *enum_ty = self.map_tid(*enum_ty),
            HirStmtKind::FreeArray {
                element_cleanup, ..
            } => self.remap_array_cleanup(element_cleanup),
            HirStmtKind::ArrayFill(af) => af.elem_ty = self.rewrite_ty(&af.elem_ty),
            HirStmtKind::ArrayCopy(ac) => ac.elem_ty = self.rewrite_ty(&ac.elem_ty),
            // `throw e` separately stamps the thrown class id codegen hands
            // to `__axle_throw` for catch dispatch (`value`'s ctor is reached
            // via `visit_call_target`, but this copy is not).
            HirStmtKind::Throw(t) => self.map_tid_opt(&mut t.thrown_class),
            // `super(args)` carries the resolved base-ctor `FunctionId`.
            HirStmtKind::SuperCall(sc) => {
                if let Some(fid) = &mut sc.base_ctor {
                    self.map_fid(fid);
                }
            }
            // No directly-embedded id; the catch clauses' `exception_types`
            // and a resource's `ty` are reached by the overridden
            // `visit_catch_clause` / `visit_resource_decl` below, blocks /
            // sub-expressions by the descent walk.
            HirStmtKind::Expression(_)
            | HirStmtKind::Return(_)
            | HirStmtKind::If(_)
            | HirStmtKind::While(_)
            | HirStmtKind::DoWhile(_)
            | HirStmtKind::ForLoop(_)
            | HirStmtKind::ForOf(_)
            | HirStmtKind::Break
            | HirStmtKind::Continue
            | HirStmtKind::TryCatch(_)
            | HirStmtKind::TryResources(_)
            | HirStmtKind::Synchronized(_)
            | HirStmtKind::Defer(_)
            | HirStmtKind::Free(_)
            // Inserted after this remap runs (only on carried collection
            // instances); never reached here.
            | HirStmtKind::ReclaimSlot { .. }
            | HirStmtKind::StringFree(_)
            | HirStmtKind::MutexDestroy(_)
            | HirStmtKind::DropArray { .. }
            | HirStmtKind::Block(_)
            | HirStmtKind::NestedItem(_)
            | HirStmtKind::Error => {}
        }
        axle_hir::visitor::walk_hir_stmt_mut(self, stmt);
    }

    fn visit_match_arm(&mut self, arm: &mut HirMatchArm) {
        self.remap_pattern(&mut arm.pattern);
        axle_hir::visitor::walk_hir_match_arm_mut(self, arm);
    }

    fn visit_catch_clause(&mut self, clause: &mut HirCatchClause) {
        // Each `catch e : T` member type carries a class id the codegen
        // matches the runtime exception tag against.
        for t in &mut clause.exception_types {
            *t = self.rewrite_ty(t);
        }
        axle_hir::visitor::walk_hir_catch_clause_mut(self, clause);
    }

    fn visit_resource_decl(&mut self, resource: &mut HirResourceDecl) {
        // `with (r : T = …)` — the resource's declared type.
        resource.ty = self.rewrite_ty(&resource.ty);
        axle_hir::visitor::walk_hir_resource_decl_mut(self, resource);
    }

    fn visit_lvalue(&mut self, lvalue: &mut HirLValue) {
        if let HirLValue::Field { origin, .. } = lvalue {
            *origin = self.map_tid(*origin);
        }
        axle_hir::visitor::walk_hir_lvalue_mut(self, lvalue);
    }

    fn visit_call_target(&mut self, target: &mut HirCallTarget) {
        // Exhaustive: a new `HirCallTarget` carrying an id must break here.
        match target {
            HirCallTarget::Method { class, .. } => *class = self.map_tid(*class),
            HirCallTarget::Constructor(class) => *class = self.map_tid(*class),
            HirCallTarget::TraitMethod { trait_id, .. } => *trait_id = self.map_tid(*trait_id),
            HirCallTarget::Function(fid) => self.map_fid(fid),
            HirCallTarget::Builtin(_)
            | HirCallTarget::VectorBuiltin { .. }
            | HirCallTarget::Lambda(_)
            | HirCallTarget::Import(_) => {}
        }
    }
}

/// Rewrites self-class `Method` call-target slots through a prepared
/// `stdlib slot → user slot` map. Only `visit_call_target` is overridden;
/// the default walk reaches every call target.
pub(super) struct MethodSlotRemapper<'a> {
    pub(super) class: TypeId,
    pub(super) slot_map: &'a [Option<MethodId>],
}

impl<'a> HirVisitMut for MethodSlotRemapper<'a> {
    fn visit_call_target(&mut self, target: &mut HirCallTarget) {
        if let HirCallTarget::Method { class, method } = target {
            if *class == self.class {
                if let Some(Some(new_slot)) = self.slot_map.get(method.0 as usize) {
                    *method = *new_slot;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{HirBlock, HirExprKind, HirNodeId};

    fn tid(n: u32) -> TypeId {
        TypeId::new(n)
    }

    /// The remapper translates a `User(stdlib_id)` annotation through the
    /// map, and leaves an unmapped id put.
    #[test]
    fn test_remapper_rewrites_user_type_via_map() {
        let mut map = HashMap::new();
        map.insert(tid(3), tid(11));
        let fn_map = HashMap::new();
        let string_map = HashMap::new();
        let mut ids = NodeIdAllocator::new(0);
        let remap = StdlibBodyRemapper {
            type_map: &map,
            fn_map: &fn_map,
            string_map: &string_map,
            ids: &mut ids,
        };
        assert_eq!(
            remap.rewrite_ty(&HirType::User(tid(3))),
            HirType::User(tid(11))
        );
        assert_eq!(
            remap.rewrite_ty(&HirType::User(tid(7))),
            HirType::User(tid(7))
        );
        assert_eq!(remap.map_tid(tid(3)), tid(11));
    }

    /// A method call target naming a stdlib class id is retargeted to the
    /// user class id; a free-function target through the fn map.
    #[test]
    fn test_remapper_retargets_call_targets() {
        let mut map = HashMap::new();
        map.insert(tid(3), tid(11));
        let mut fn_map = HashMap::new();
        fn_map.insert(FunctionId::new(2), FunctionId::new(20));
        let string_map = HashMap::new();
        let mut ids = NodeIdAllocator::new(0);
        let mut remap = StdlibBodyRemapper {
            type_map: &map,
            fn_map: &fn_map,
            string_map: &string_map,
            ids: &mut ids,
        };

        let mut method = HirCallTarget::Method {
            class: tid(3),
            method: MethodId::new(1),
        };
        remap.visit_call_target(&mut method);
        assert_eq!(
            method,
            HirCallTarget::Method {
                class: tid(11),
                method: MethodId::new(1),
            }
        );

        let mut free = HirCallTarget::Function(FunctionId::new(2));
        remap.visit_call_target(&mut free);
        assert_eq!(free, HirCallTarget::Function(FunctionId::new(20)));
    }

    /// An embedded class id on a cleanup statement (`StackDtor`) is
    /// retargeted, and a destructuring pattern's `class_id` too.
    #[test]
    fn test_remapper_rewrites_cleanup_stmt_and_pattern_ids() {
        let mut map = HashMap::new();
        map.insert(tid(3), tid(11));
        let fn_map = HashMap::new();
        let string_map = HashMap::new();
        let mut ids = NodeIdAllocator::new(0);
        let remap = StdlibBodyRemapper {
            type_map: &map,
            fn_map: &fn_map,
            string_map: &string_map,
            ids: &mut ids,
        };
        let mut p = HirPattern::Struct {
            class_id: tid(3),
            fields: vec![],
        };
        remap.remap_pattern(&mut p);
        assert!(matches!(p, HirPattern::Struct { class_id, .. } if class_id == tid(11)));

        let mut c = ArrayElementCleanup::DtorThenFree(tid(3));
        remap.remap_array_cleanup(&mut c);
        assert!(matches!(c, ArrayElementCleanup::DtorThenFree(t) if t == tid(11)));
    }

    /// Every visited expression is assigned a fresh node id.
    #[test]
    fn test_remapper_reallocates_node_ids() {
        let map = HashMap::new();
        let fn_map = HashMap::new();
        let string_map = HashMap::new();
        let mut ids = NodeIdAllocator::new(100);
        let mut remap = StdlibBodyRemapper {
            type_map: &map,
            fn_map: &fn_map,
            string_map: &string_map,
            ids: &mut ids,
        };
        let mut block = HirBlock::empty(Span::dummy());
        block.result = Some(Box::new(HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(7),
        )));
        remap.visit_block(&mut block);
        assert!(
            ids.high_water() >= 101,
            "a node id was minted past the seed"
        );
    }
}
