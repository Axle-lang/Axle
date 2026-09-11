//! `HirTypeIdRewrite` — the shared exhaustive walker that rewrites every
//! embedded `TypeId` / `HirType` / `FunctionId` / `StringId` annotation a
//! body carries, and mints a fresh `HirNodeId` per node.
//!
//! Two stdlib-instantiation walkers were byte-for-byte structural twins
//! over this same exhaustive skeleton, differing only in the per-field
//! mapping op: generic-body **substitution** (`TypeParam(i)→args[i]` +
//! `User(template)→User(instance)`) and stdlib-body **remap** (id → user
//! id via prepared maps). Both are expressed here through the mapping
//! closures — a `template→instance` check *is* `map_tid`, a remap-only
//! field (a `StringLiteral`, a `FunctionId`) is a no-op under an identity
//! closure. The exhaustive match (a new HIR variant carrying a type/id
//! must break the build so its rewrite is considered — CONV-003/028) lives
//! once instead of drifting across two copies.
//!
//! What stays with the caller: substitution's `match type` fold (a
//! prepass) and the `HirLocal.ty` / signature annotations the visitor walk
//! doesn't reach (the caller applies `map_ty` to those directly).

use crate::expr::HirLValue;
use crate::stmt::{ArrayElementCleanup, HirCatchClause, HirResourceDecl, HirStmtKind};
use crate::visitor::{self, HirVisitMut};
use crate::{
    FunctionId, HirCallTarget, HirExpr, HirExprKind, HirMatchArm, HirMatchTypePattern, HirPattern,
    HirStmt, HirType, NodeIdAllocator, StringId, TypeId,
};

/// Configurable rewriter over a body's embedded type/id annotations.
///
/// The four `map_*` closures decide how each annotation is retargeted;
/// `ids` mints fresh node ids per node; `rewrite_match_arms` chooses
/// whether a surviving `match type`'s `Exact` arm patterns are rewritten
/// (the stdlib remap does; substitution leaves them for a later per-arm
/// resolution).
pub struct HirTypeIdRewrite<'a> {
    /// Fresh-node-id source — every visited expression is re-stamped so the
    /// cloned subtree owns a unique id range.
    pub ids: &'a mut NodeIdAllocator,
    /// Retarget a raw `TypeId` (a ground class/enum id field).
    pub map_tid: &'a dyn Fn(TypeId) -> TypeId,
    /// Retarget a full `HirType` (may carry `TypeParam` / nested user ids).
    pub map_ty: &'a dyn Fn(&HirType) -> HirType,
    /// Retarget a `FunctionId` (identity when the caller has no fn map).
    pub map_fid: &'a dyn Fn(FunctionId) -> FunctionId,
    /// Retarget an interned `StringId` (identity when there is no string map).
    pub map_sid: &'a dyn Fn(StringId) -> StringId,
    /// Rewrite a surviving `match type`'s `Exact` arm patterns too.
    pub rewrite_match_arms: bool,
}

impl HirTypeIdRewrite<'_> {
    fn tid(&self, id: TypeId) -> TypeId {
        (self.map_tid)(id)
    }

    fn ty(&self, t: &HirType) -> HirType {
        (self.map_ty)(t)
    }

    fn tid_opt(&self, id: &mut Option<TypeId>) {
        if let Some(c) = id {
            *c = self.tid(*c);
        }
    }

    /// Retarget the element-dtor class id an `ArrayElementCleanup` carries.
    /// Shared by the `FreeArray` and `ReclaimSlot` statement arms — both
    /// embed the same cleanup, so both must remap it in lock-step.
    fn remap_array_cleanup(&self, cleanup: &mut ArrayElementCleanup) {
        match cleanup {
            ArrayElementCleanup::RefcountDec(Some(t), _) | ArrayElementCleanup::DtorThenFree(t) => {
                *t = self.tid(*t)
            }
            // `FreeString` carries no class id (a bare `string`); `WeakDec`
            // carries none either (a weak drop needs no dtor lookup).
            ArrayElementCleanup::RefcountDec(None, _)
            | ArrayElementCleanup::None
            | ArrayElementCleanup::WeakDec
            | ArrayElementCleanup::FreeString => {}
        }
    }

    /// Retarget the class / enum ids a destructuring pattern carries,
    /// recursing through `Or` / `Struct` sub-patterns.
    fn remap_pattern(&self, pattern: &mut HirPattern) {
        match pattern {
            HirPattern::Struct { class_id, fields } => {
                *class_id = self.tid(*class_id);
                for (_, sub) in fields {
                    self.remap_pattern(sub);
                }
            }
            HirPattern::EnumVariant { enum_ty, .. } => *enum_ty = self.tid(*enum_ty),
            HirPattern::Or(subs) => subs.iter_mut().for_each(|s| self.remap_pattern(s)),
            // The interner id is build-relative exactly like the one an
            // expression string literal carries, and is retargeted through
            // the same map: a stdlib-relative id surviving into user HIR
            // materialises whichever string inherited the slot, so the arm
            // compares the wrong text with nothing red.
            HirPattern::StringLiteral { value, .. } => *value = (self.map_sid)(*value),
            HirPattern::Wildcard
            | HirPattern::Binding(_)
            | HirPattern::IntLiteral(_)
            | HirPattern::BoolLiteral(_)
            | HirPattern::CharLiteral(_)
            | HirPattern::NullLiteral
            // The bound / value expressions these carry are reached by the
            // descent walk, which retargets every id on them.
            | HirPattern::IntRange { .. }
            | HirPattern::ConstEq { .. }
            | HirPattern::Unsupported(_) => {}
        }
    }
}

impl HirVisitMut for HirTypeIdRewrite<'_> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        expr.id = self.ids.fresh();
        expr.ty = self.ty(&expr.ty);
        // Exhaustive (no `_`): the embedded annotations here are the ones the
        // descent walk can't reach (`expr.ty` above covers the node's own
        // type; sub-expressions ride `walk_hir_expr_mut`).
        match &mut expr.kind {
            HirExprKind::Field(f) | HirExprKind::SafeField(f) => f.origin = self.tid(f.origin),
            HirExprKind::HeapAlloc(a)
            | HirExprKind::StackAlloc(a)
            | HirExprKind::SharedAlloc(a) => a.ty = self.tid(a.ty),
            HirExprKind::ArenaAlloc(a) => a.ty = self.tid(a.ty),
            // A prefetch annotates nothing: its address expression carries
            // whatever types it carries, and the descent walk reaches it.
            HirExprKind::Prefetch(_) => {}
            HirExprKind::StructInit(s) => s.ty = self.tid(s.ty),
            HirExprKind::MallocArray(m) => m.elem = self.ty(&m.elem),
            // `unified_ty` can carry a `User` / `TypeParam` type; a stale
            // template id surviving monomorphisation into an instance body
            // is a silent miscompile, so both binary payloads retarget it.
            HirExprKind::CmpBinary(c) => c.unified_ty = self.ty(&c.unified_ty),
            HirExprKind::ArithBinary(b) => b.unified_ty = self.ty(&b.unified_ty),
            HirExprKind::EnumCtor { enum_ty, .. } => *enum_ty = self.tid(*enum_ty),
            HirExprKind::ScopedPath { namespace, .. } => *namespace = self.tid(*namespace),
            HirExprKind::Cast(c) => c.to = self.ty(&c.to),
            // A measurement names the type it measures, so it is rewritten
            // like any other type-carrying node — a stale id here would
            // measure whichever type inherited the slot.
            HirExprKind::LayoutQuery(q) => q.ty = self.ty(&q.ty),
            HirExprKind::TypeCheck(t) => t.against = self.tid(t.against),
            HirExprKind::StringLiteral(sid) => *sid = (self.map_sid)(*sid),
            HirExprKind::MatchType(mt) => {
                mt.scrutinee_ty = self.ty(&mt.scrutinee_ty);
                if self.rewrite_match_arms {
                    for arm in &mut mt.arms {
                        match &mut arm.pattern {
                            HirMatchTypePattern::Exact(p) => *p = self.ty(p),
                            HirMatchTypePattern::AnyOf(ps) => {
                                for p in ps.iter_mut() {
                                    *p = self.ty(p);
                                }
                            }
                            HirMatchTypePattern::Wildcard => {}
                        }
                    }
                }
            }
            HirExprKind::RefcountInc { class_id, .. }
            | HirExprKind::RefcountDec { class_id, .. } => self.tid_opt(class_id),
            // The per-slot copy-inc class id must retarget on
            // monomorphisation — a stale template id would inc the wrong
            // class's refcount header (a silent double-free / leak).
            HirExprKind::ArrayConcat { copy_inc, .. } => self.tid_opt(copy_inc),
            HirExprKind::CoroCreate(cc) => {
                cc.frame_type = self.tid(cc.frame_type);
                cc.resume = (self.map_fid)(cc.resume);
            }
            // The join's element result type can carry a `User` / `TypeParam`
            // type — a stale template type surviving monomorphisation would
            // narrow a joined child result against the wrong class.
            HirExprKind::JoinCreate(jc) => jc.elem_result = self.ty(&jc.elem_result),
            // A function value references a top-level function by id — retarget
            // it when function ids are remapped (a stale id would call the
            // wrong function).
            HirExprKind::FnValue(fid) => *fid = (self.map_fid)(*fid),
            // A capturing closure references its hoisted body by id and
            // carries the captured field types — retarget both.
            HirExprKind::Closure(c) => {
                c.fid = (self.map_fid)(c.fid);
                for capture in &mut c.captures {
                    capture.ty = self.ty(&capture.ty);
                }
            }
            // Everything else embeds no type/id beyond `expr.ty` and its
            // sub-expressions.
            HirExprKind::IntLiteral(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::NullLiteral
            | HirExprKind::Local(_)
            | HirExprKind::Param(_)
            | HirExprKind::Global(_)
            | HirExprKind::Index(_)
            | HirExprKind::ArrayLen(_)
            | HirExprKind::SelfExpr
            | HirExprKind::LogicBinary(_)
            | HirExprKind::BitBinary(_)
            | HirExprKind::RangeBinary(_)
            | HirExprKind::StringConcat { .. }
            | HirExprKind::Unary(_)
            | HirExprKind::Call(_)
            | HirExprKind::ArrayInit(_)
            | HirExprKind::HeapArrayInit { .. }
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
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Error => {}
        }
        visitor::walk_hir_expr_mut(self, expr);
    }

    fn visit_stmt(&mut self, stmt: &mut HirStmt) {
        match &mut stmt.kind {
            HirStmtKind::VariableDecl(d) => d.ty = self.ty(&d.ty),
            HirStmtKind::StackDtor { class, .. } => *class = self.tid(*class),
            // A handle teardown addresses the class's `close` by `FunctionId`;
            // a monomorphised instance body must retarget it the way
            // `SuperCall` retargets its base ctor. (drop-insertion runs after
            // monomorphisation, so this is defensive — the node is not present
            // in a template body today.)
            HirStmtKind::CloseStdlibHandle { teardown, .. } => {
                *teardown = (self.map_fid)(*teardown)
            }
            HirStmtKind::DropOwnedObject { class_id, .. } => self.tid_opt(class_id),
            HirStmtKind::DropEnumPayload { enum_ty, .. } => *enum_ty = self.tid(*enum_ty),
            HirStmtKind::FreeArray {
                element_cleanup, ..
            } => self.remap_array_cleanup(element_cleanup),
            HirStmtKind::ReclaimSlot { cleanup, .. } => self.remap_array_cleanup(cleanup),
            HirStmtKind::ArrayFill(af) => af.elem_ty = self.ty(&af.elem_ty),
            HirStmtKind::ArrayCopy(ac) => ac.elem_ty = self.ty(&ac.elem_ty),
            HirStmtKind::ArrayMove(am) => am.elem_ty = self.ty(&am.elem_ty),
            HirStmtKind::Throw(t) => self.tid_opt(&mut t.thrown_class),
            HirStmtKind::SuperCall(sc) => {
                if let Some(fid) = &mut sc.base_ctor {
                    *fid = (self.map_fid)(*fid);
                }
            }
            // The closure-env teardown carries the environment struct's field
            // types (a captured `T` monomorphises to a concrete type) and the
            // per-field co-owned `Shared<T>` class ids — a stale `TypeParam` in
            // `field_tys` or a stale template `class_id` surviving into an
            // instance body would GEP / destruct the wrong layout on the
            // env-free path (a silent miscompile / wrong-vtable teardown).
            HirStmtKind::DropClosureEnv {
                field_tys,
                owned_fields,
                ..
            } => {
                for t in field_tys.iter_mut() {
                    *t = self.ty(t);
                }
                for f in owned_fields.iter_mut() {
                    self.tid_opt(&mut f.class_id);
                }
            }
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
            | HirStmtKind::StringFree(_)
            | HirStmtKind::MutexDestroy(_)
            | HirStmtKind::DropArray { .. }
            | HirStmtKind::Block(_)
            | HirStmtKind::NestedItem(_)
            | HirStmtKind::Error => {}
        }
        visitor::walk_hir_stmt_mut(self, stmt);
    }

    fn visit_lvalue(&mut self, lvalue: &mut HirLValue) {
        if let HirLValue::Field { origin, .. } = lvalue {
            *origin = self.tid(*origin);
        }
        visitor::walk_hir_lvalue_mut(self, lvalue);
    }

    fn visit_call_target(&mut self, target: &mut HirCallTarget) {
        // Exhaustive: a new `HirCallTarget` carrying an id must break here.
        match target {
            HirCallTarget::Method { class, .. } => *class = self.tid(*class),
            HirCallTarget::Constructor(class) => *class = self.tid(*class),
            HirCallTarget::TraitMethod { trait_id, .. } => *trait_id = self.tid(*trait_id),
            HirCallTarget::Function(fid) => *fid = (self.map_fid)(*fid),
            // `Indirect`'s callee is a sub-expression walked by
            // `walk_hir_expr_mut`, so its embedded ids are retargeted there.
            HirCallTarget::Builtin(_)
            | HirCallTarget::VectorBuiltin { .. }
            | HirCallTarget::Indirect(_)
            | HirCallTarget::Import(_) => {}
        }
    }

    fn visit_catch_clause(&mut self, clause: &mut HirCatchClause) {
        for t in &mut clause.exception_types {
            *t = self.ty(t);
        }
        visitor::walk_hir_catch_clause_mut(self, clause);
    }

    fn visit_match_arm(&mut self, arm: &mut HirMatchArm) {
        self.remap_pattern(&mut arm.pattern);
        visitor::walk_hir_match_arm_mut(self, arm);
    }

    fn visit_resource_decl(&mut self, resource: &mut HirResourceDecl) {
        resource.ty = self.ty(&resource.ty);
        visitor::walk_hir_resource_decl_mut(self, resource);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use axle_diagnostics::Span;

    use super::*;
    use crate::expr::Capture;
    use crate::expr::CaptureMode;
    use crate::expr::CaptureSource;
    use crate::expr::EnvTier;
    use crate::expr::OwnedEnvField;
    use crate::ids::ArenaId;
    use crate::ids::BuiltinId;
    use crate::ops::CastKind;
    use crate::ArithOp;
    use crate::ArrayBulkMode;
    use crate::CmpOp;
    use crate::FillByte;
    use crate::HirAllocStrategy;
    use crate::MallocRuntimeCheck;
    use crate::RefcountAtomicity;
    use crate::ScalarSignedness;
    use crate::{HirBlock, HirExprKind, HirNodeId, LocalId, MethodId};

    fn tid(n: u32) -> TypeId {
        TypeId::new(n)
    }

    /// Build a rewriter that maps type id 3→11 (identity elsewhere) and run
    /// `body` — mirrors the stdlib-remap configuration.
    #[allow(clippy::wildcard_enum_match_arm)]
    fn with_map3to11(body: &mut HirBlock, ids: &mut NodeIdAllocator) {
        let mut map = HashMap::new();
        map.insert(tid(3), tid(11));
        let map_tid = |id: TypeId| map.get(&id).copied().unwrap_or(id);
        let map_ty = |t: &HirType| match t {
            HirType::User(i) => HirType::User(map_tid(*i)),
            other => other.clone(),
        };
        let id_fid = |f: FunctionId| f;
        let id_sid = |s: StringId| s;
        let mut rw = HirTypeIdRewrite {
            ids,
            map_tid: &map_tid,
            map_ty: &map_ty,
            map_fid: &id_fid,
            map_sid: &id_sid,
            rewrite_match_arms: true,
        };
        rw.visit_block(body);
    }

    /// A bare, un-typed leaf expression — used where a test only cares
    /// about the field it inspects afterwards, not the expression itself.
    fn dummy_expr(ty: HirType) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, HirExprKind::SelfExpr)
    }

    /// Build a rewriter (type id 3→11 always; fn id 5→20 and string id
    /// 2→9 gated by `remap_fid`/`remap_sid` so a test can prove the
    /// *identity* path too) and hand it to `run` to drive against
    /// whatever HIR fragment the caller captures by reference.
    ///
    /// Every map lives on this function's stack frame — `run` only ever
    /// receives a short-lived `&mut HirTypeIdRewrite`, so no lifetime
    /// juggling leaks into the call sites.
    #[allow(clippy::wildcard_enum_match_arm)]
    fn with_full_rewrite<R>(
        ids: &mut NodeIdAllocator,
        remap_fid: bool,
        remap_sid: bool,
        rewrite_match_arms: bool,
        run: impl FnOnce(&mut HirTypeIdRewrite) -> R,
    ) -> R {
        let map_tid = |id: TypeId| if id == tid(3) { tid(11) } else { id };
        let map_ty = |t: &HirType| match t {
            HirType::User(i) => HirType::User(map_tid(*i)),
            other => other.clone(),
        };
        let map_fid = |f: FunctionId| {
            if remap_fid && f == FunctionId::new(5) {
                FunctionId::new(20)
            } else {
                f
            }
        };
        let map_sid = |s: StringId| {
            if remap_sid && s == StringId::new(2) {
                StringId::new(9)
            } else {
                s
            }
        };
        let mut rw = HirTypeIdRewrite {
            ids,
            map_tid: &map_tid,
            map_ty: &map_ty,
            map_fid: &map_fid,
            map_sid: &map_sid,
            rewrite_match_arms,
        };
        run(&mut rw)
    }

    #[test]
    #[allow(clippy::wildcard_enum_match_arm)]
    fn test_rewrite_retargets_field_origin_and_reallocs_ids() {
        let mut block = HirBlock::empty(Span::dummy());
        let recv = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::User(tid(3)),
            HirExprKind::SelfExpr,
        );
        block.result = Some(Box::new(HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::User(tid(3)),
            HirExprKind::Field(crate::HirFieldExpr {
                receiver: Box::new(recv),
                index: 0,
                origin: tid(3),
                load_attrs: Default::default(),
            }),
        )));
        let mut ids = NodeIdAllocator::new(100);
        with_map3to11(&mut block, &mut ids);
        let field = block.result.as_ref().unwrap();
        assert_eq!(field.ty, HirType::User(tid(11)));
        match &field.kind {
            HirExprKind::Field(f) => assert_eq!(f.origin, tid(11)),
            _ => panic!("expected Field"),
        }
        assert!(ids.high_water() >= 101, "a fresh node id was minted");
    }

    #[test]
    fn test_rewrite_retargets_call_target_class() {
        let mut t = HirCallTarget::Method {
            class: tid(3),
            method: MethodId::new(1),
        };
        let map = {
            let mut m = HashMap::new();
            m.insert(tid(3), tid(11));
            m
        };
        let map_tid = |id: TypeId| map.get(&id).copied().unwrap_or(id);
        let map_ty = |t: &HirType| t.clone();
        let id_fid = |f: FunctionId| f;
        let id_sid = |s: StringId| s;
        let mut ids = NodeIdAllocator::new(0);
        let mut rw = HirTypeIdRewrite {
            ids: &mut ids,
            map_tid: &map_tid,
            map_ty: &map_ty,
            map_fid: &id_fid,
            map_sid: &id_sid,
            rewrite_match_arms: true,
        };
        rw.visit_call_target(&mut t);
        assert!(matches!(
            t,
            HirCallTarget::Method { class, method }
                if class == tid(11) && method == MethodId::new(1)
        ));
    }

    #[test]
    fn test_rewrite_retargets_arith_and_cmp_unified_ty() {
        // A template-typed `unified_ty` surviving un-remapped in an instance
        // body would make codegen coerce operands against the stale template
        // id — a silent miscompile. Both binary payloads carrying the field
        // must retarget it.
        fn user3(kind: HirExprKind) -> Box<HirExpr> {
            Box::new(HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::User(tid(3)),
                kind,
            ))
        }
        let arith = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::User(tid(3)),
            HirExprKind::ArithBinary(crate::HirArithBinary {
                div: Default::default(),
                op: ArithOp::Add,
                lhs: user3(HirExprKind::SelfExpr),
                rhs: user3(HirExprKind::SelfExpr),
                unified_ty: HirType::User(tid(3)),
                signedness: ScalarSignedness::default(),
            }),
        );
        let mut block = HirBlock::empty(Span::dummy());
        block.result = Some(Box::new(HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Bool,
            HirExprKind::CmpBinary(crate::HirCmpBinary {
                op: CmpOp::Eq,
                lhs: Box::new(arith),
                rhs: user3(HirExprKind::SelfExpr),
                unified_ty: HirType::User(tid(3)),
                signedness: ScalarSignedness::default(),
            }),
        )));
        let mut ids = NodeIdAllocator::new(0);
        with_map3to11(&mut block, &mut ids);
        let HirExprKind::CmpBinary(cmp) = &block.result.as_ref().unwrap().kind else {
            unreachable!("test fixture set a CmpBinary result above");
        };
        assert_eq!(cmp.unified_ty, HirType::User(tid(11)));
        let HirExprKind::ArithBinary(arith) = &cmp.lhs.kind else {
            unreachable!("test fixture nested an ArithBinary lhs above");
        };
        assert_eq!(arith.unified_ty, HirType::User(tid(11)));
    }

    #[test]
    fn test_rewrite_retargets_reclaim_slot_cleanup_class() {
        // A `ReclaimSlot` whose cleanup embeds a template class id must have
        // that id remapped in lock-step with `FreeArray` — otherwise a
        // reclaim of a generic element would run its destructor against a
        // stale template class id.
        let place = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::User(tid(3)),
            HirExprKind::SelfExpr,
        );
        let stmt = HirStmt::new(
            crate::HirStmtKind::ReclaimSlot {
                place,
                cleanup: crate::ArrayElementCleanup::DtorThenFree(tid(3)),
            },
            Span::dummy(),
        );
        let mut block = HirBlock::new(vec![stmt], Span::dummy());
        let mut ids = NodeIdAllocator::new(0);
        with_map3to11(&mut block, &mut ids);
        let crate::HirStmtKind::ReclaimSlot { cleanup, .. } = &block.stmts[0].kind else {
            unreachable!("test fixture pushed a ReclaimSlot above");
        };
        assert_eq!(*cleanup, crate::ArrayElementCleanup::DtorThenFree(tid(11)));
    }

    // ── visit_stmt: the compiler-inserted teardown statements ──────────
    //
    // Each of these embeds a class/enum id used at scope-exit to pick a
    // destructor / refcount / free path. A missed remap here fires the
    // teardown of the STALE (pre-remap) class — for a stdlib generic
    // instantiation that is a destructor call against the wrong vtable.

    #[test]
    fn test_rewrite_retargets_stack_dtor_class() {
        let mut stmt = HirStmt::new(
            HirStmtKind::StackDtor {
                class: tid(3),
                ptr: dummy_expr(HirType::User(tid(3))),
            },
            Span::dummy(),
        );
        let mut ids = NodeIdAllocator::new(0);
        with_full_rewrite(&mut ids, false, false, true, |rw| rw.visit_stmt(&mut stmt));
        let HirStmtKind::StackDtor { class, .. } = &stmt.kind else {
            unreachable!("test fixture built a StackDtor above");
        };
        assert_eq!(*class, tid(11));
    }

    #[test]
    fn test_rewrite_retargets_drop_owned_object_class_when_some() {
        let mut stmt = HirStmt::new(
            HirStmtKind::DropOwnedObject {
                class_id: Some(tid(3)),
                ptr: dummy_expr(HirType::User(tid(3))),
                nullable: false,
            },
            Span::dummy(),
        );
        let mut ids = NodeIdAllocator::new(0);
        with_full_rewrite(&mut ids, false, false, true, |rw| rw.visit_stmt(&mut stmt));
        let HirStmtKind::DropOwnedObject { class_id, .. } = &stmt.kind else {
            unreachable!("test fixture built a DropOwnedObject above");
        };
        assert_eq!(*class_id, Some(tid(11)));
    }

    /// Anti-regression for `tid_opt`: a `None` class id (a POD-payload
    /// `HeapOwned<T>`, no destructor to run) must stay `None` — treating
    /// it as an implicit `TypeId(0)` would smuggle the unresolved
    /// sentinel into codegen (CONV-025).
    #[test]
    fn test_rewrite_leaves_drop_owned_object_none_class_untouched() {
        let mut stmt = HirStmt::new(
            HirStmtKind::DropOwnedObject {
                class_id: None,
                ptr: dummy_expr(HirType::I32),
                nullable: false,
            },
            Span::dummy(),
        );
        let mut ids = NodeIdAllocator::new(0);
        with_full_rewrite(&mut ids, false, false, true, |rw| rw.visit_stmt(&mut stmt));
        let HirStmtKind::DropOwnedObject { class_id, .. } = &stmt.kind else {
            unreachable!("test fixture built a DropOwnedObject above");
        };
        assert_eq!(*class_id, None);
    }

    #[test]
    fn test_rewrite_retargets_drop_enum_payload_enum_ty() {
        let mut stmt = HirStmt::new(
            HirStmtKind::DropEnumPayload {
                local: LocalId::new(0),
                enum_ty: tid(3),
            },
            Span::dummy(),
        );
        let mut ids = NodeIdAllocator::new(0);
        with_full_rewrite(&mut ids, false, false, true, |rw| rw.visit_stmt(&mut stmt));
        let HirStmtKind::DropEnumPayload { enum_ty, .. } = &stmt.kind else {
            unreachable!("test fixture built a DropEnumPayload above");
        };
        assert_eq!(*enum_ty, tid(11));
    }

    #[test]
    fn test_rewrite_retargets_free_array_refcount_dec_class() {
        let mut stmt = HirStmt::new(
            HirStmtKind::FreeArray {
                ptr: dummy_expr(HirType::I32),
                element_cleanup: crate::ArrayElementCleanup::RefcountDec(
                    Some(tid(3)),
                    RefcountAtomicity::default(),
                ),
            },
            Span::dummy(),
        );
        let mut ids = NodeIdAllocator::new(0);
        with_full_rewrite(&mut ids, false, false, true, |rw| rw.visit_stmt(&mut stmt));
        let HirStmtKind::FreeArray {
            element_cleanup, ..
        } = &stmt.kind
        else {
            unreachable!("test fixture built a FreeArray above");
        };
        assert_eq!(
            *element_cleanup,
            crate::ArrayElementCleanup::RefcountDec(Some(tid(11)), RefcountAtomicity::default())
        );
    }

    /// A `None`-carrying / class-free cleanup variant has no id to remap —
    /// it must survive the rewrite byte-for-byte.
    #[test]
    fn test_rewrite_leaves_free_array_string_cleanup_untouched() {
        let mut stmt = HirStmt::new(
            HirStmtKind::FreeArray {
                ptr: dummy_expr(HirType::String),
                element_cleanup: crate::ArrayElementCleanup::FreeString,
            },
            Span::dummy(),
        );
        let mut ids = NodeIdAllocator::new(0);
        with_full_rewrite(&mut ids, false, false, true, |rw| rw.visit_stmt(&mut stmt));
        let HirStmtKind::FreeArray {
            element_cleanup, ..
        } = &stmt.kind
        else {
            unreachable!("test fixture built a FreeArray above");
        };
        assert_eq!(*element_cleanup, crate::ArrayElementCleanup::FreeString);
    }

    #[test]
    fn test_rewrite_retargets_array_fill_elem_ty() {
        let mut stmt = HirStmt::new(
            HirStmtKind::ArrayFill(crate::HirArrayFillStmt {
                dst: dummy_expr(HirType::User(tid(3))),
                elem_ty: HirType::User(tid(3)),
                range: crate::HirRangeBinary {
                    inclusive: false,
                    lo: Box::new(dummy_expr(HirType::I32)),
                    hi: Box::new(dummy_expr(HirType::I32)),
                    signedness: Default::default(),
                },
                value: dummy_expr(HirType::I32),
                fill_byte: FillByte::Const(0),
            }),
            Span::dummy(),
        );
        let mut ids = NodeIdAllocator::new(0);
        with_full_rewrite(&mut ids, false, false, true, |rw| rw.visit_stmt(&mut stmt));
        let HirStmtKind::ArrayFill(af) = &stmt.kind else {
            unreachable!("test fixture built an ArrayFill above");
        };
        assert_eq!(af.elem_ty, HirType::User(tid(11)));
    }

    #[test]
    fn test_rewrite_retargets_array_copy_elem_ty() {
        let mut stmt = HirStmt::new(
            HirStmtKind::ArrayCopy(crate::HirArrayCopyStmt {
                dst: dummy_expr(HirType::User(tid(3))),
                src: dummy_expr(HirType::User(tid(3))),
                elem_ty: HirType::User(tid(3)),
                range: crate::HirRangeBinary {
                    inclusive: false,
                    lo: Box::new(dummy_expr(HirType::I32)),
                    hi: Box::new(dummy_expr(HirType::I32)),
                    signedness: Default::default(),
                },
                lower_mode: ArrayBulkMode::RuntimeIntrinsic,
            }),
            Span::dummy(),
        );
        let mut ids = NodeIdAllocator::new(0);
        with_full_rewrite(&mut ids, false, false, true, |rw| rw.visit_stmt(&mut stmt));
        let HirStmtKind::ArrayCopy(ac) = &stmt.kind else {
            unreachable!("test fixture built an ArrayCopy above");
        };
        assert_eq!(ac.elem_ty, HirType::User(tid(11)));
    }

    #[test]
    fn test_rewrite_retargets_array_move_elem_ty() {
        let mut stmt = HirStmt::new(
            HirStmtKind::ArrayMove(crate::HirArrayMoveStmt {
                dst: dummy_expr(HirType::User(tid(3))),
                src: dummy_expr(HirType::User(tid(3))),
                elem_ty: HirType::User(tid(3)),
                range: crate::HirRangeBinary {
                    inclusive: false,
                    lo: Box::new(dummy_expr(HirType::I32)),
                    hi: Box::new(dummy_expr(HirType::I32)),
                    signedness: Default::default(),
                },
                dst_offset: 0,
                src_offset: 1,
            }),
            Span::dummy(),
        );
        let mut ids = NodeIdAllocator::new(0);
        with_full_rewrite(&mut ids, false, false, true, |rw| rw.visit_stmt(&mut stmt));
        let HirStmtKind::ArrayMove(am) = &stmt.kind else {
            unreachable!("test fixture built an ArrayMove above");
        };
        assert_eq!(am.elem_ty, HirType::User(tid(11)));
    }

    #[test]
    fn test_rewrite_retargets_throw_class_when_some() {
        let mut stmt = HirStmt::new(
            HirStmtKind::Throw(crate::HirThrowStmt {
                value: dummy_expr(HirType::User(tid(3))),
                thrown_class: Some(tid(3)),
            }),
            Span::dummy(),
        );
        let mut ids = NodeIdAllocator::new(0);
        with_full_rewrite(&mut ids, false, false, true, |rw| rw.visit_stmt(&mut stmt));
        let HirStmtKind::Throw(t) = &stmt.kind else {
            unreachable!("test fixture built a Throw above");
        };
        assert_eq!(t.thrown_class, Some(tid(11)));
    }

    /// A non-class throw (e.g. an unresolved throw the abort path
    /// handles) carries no class id — it must stay `None`, not gain one.
    #[test]
    fn test_rewrite_leaves_throw_none_class_untouched() {
        let mut stmt = HirStmt::new(
            HirStmtKind::Throw(crate::HirThrowStmt {
                value: dummy_expr(HirType::I32),
                thrown_class: None,
            }),
            Span::dummy(),
        );
        let mut ids = NodeIdAllocator::new(0);
        with_full_rewrite(&mut ids, false, false, true, |rw| rw.visit_stmt(&mut stmt));
        let HirStmtKind::Throw(t) = &stmt.kind else {
            unreachable!("test fixture built a Throw above");
        };
        assert_eq!(t.thrown_class, None);
    }

    #[test]
    fn test_rewrite_retargets_drop_closure_env_field_tys_and_owned_class() {
        // A monomorphised closure-env teardown must retarget both the
        // environment field types (a captured `User(template)` → the instance
        // type) and each co-owned field's class id — otherwise the env-free
        // path GEPs the wrong layout / destructs the wrong class.
        let mut stmt = HirStmt::new(
            HirStmtKind::DropClosureEnv {
                env_local: LocalId::new(0),
                tier: EnvTier::Heap,
                field_tys: vec![HirType::User(tid(3)), HirType::I32],
                owned_fields: vec![
                    OwnedEnvField {
                        index: 0,
                        class_id: Some(tid(3)),
                    },
                    OwnedEnvField {
                        index: 1,
                        class_id: None,
                    },
                ],
            },
            Span::dummy(),
        );
        let mut ids = NodeIdAllocator::new(0);
        with_full_rewrite(&mut ids, false, false, true, |rw| rw.visit_stmt(&mut stmt));
        let HirStmtKind::DropClosureEnv {
            field_tys,
            owned_fields,
            ..
        } = &stmt.kind
        else {
            unreachable!("test fixture built a DropClosureEnv above");
        };
        assert_eq!(field_tys[0], HirType::User(tid(11)), "captured T remaps");
        assert_eq!(field_tys[1], HirType::I32, "a concrete field is untouched");
        assert_eq!(
            owned_fields[0].class_id,
            Some(tid(11)),
            "the co-owned field's class id remaps"
        );
        assert_eq!(
            owned_fields[1].class_id, None,
            "a class-free owned field stays None (never the TypeId(0) sentinel)"
        );
    }

    #[test]
    fn test_rewrite_retargets_super_call_base_ctor_via_fid_map() {
        let mut stmt = HirStmt::new(
            HirStmtKind::SuperCall(crate::HirSuperCall {
                args: Vec::new(),
                base_ctor: Some(FunctionId::new(5)),
            }),
            Span::dummy(),
        );
        let mut ids = NodeIdAllocator::new(0);
        with_full_rewrite(&mut ids, true, false, true, |rw| rw.visit_stmt(&mut stmt));
        let HirStmtKind::SuperCall(sc) = &stmt.kind else {
            unreachable!("test fixture built a SuperCall above");
        };
        assert_eq!(sc.base_ctor, Some(FunctionId::new(20)));
    }

    // ── visit_lvalue / visit_call_target / visit_catch_clause /
    //    visit_match_arm / visit_resource_decl ──────────────────────────

    #[test]
    fn test_rewrite_retargets_lvalue_field_origin() {
        let mut lvalue = HirLValue::Field {
            receiver: Box::new(dummy_expr(HirType::User(tid(3)))),
            index: 2,
            origin: tid(3),
        };
        let mut ids = NodeIdAllocator::new(0);
        with_full_rewrite(&mut ids, false, false, true, |rw| {
            rw.visit_lvalue(&mut lvalue)
        });
        let HirLValue::Field { origin, .. } = &lvalue else {
            unreachable!("test fixture built a Field lvalue above");
        };
        assert_eq!(*origin, tid(11));
    }

    #[test]
    fn test_rewrite_retargets_call_target_constructor_and_trait_method() {
        let mut ctor = HirCallTarget::Constructor(tid(3));
        let mut trait_method = HirCallTarget::TraitMethod {
            trait_id: tid(3),
            method_index: 1,
        };
        let mut ids = NodeIdAllocator::new(0);
        with_full_rewrite(&mut ids, false, false, true, |rw| {
            rw.visit_call_target(&mut ctor);
            rw.visit_call_target(&mut trait_method);
        });
        assert!(matches!(ctor, HirCallTarget::Constructor(c) if c == tid(11)));
        assert!(matches!(
            trait_method,
            HirCallTarget::TraitMethod { trait_id, method_index }
                if trait_id == tid(11) && method_index == 1
        ));
    }

    /// The id-free call-target variants (`Builtin` here) have nothing to
    /// remap — proves the wildcard no-op arm doesn't accidentally zero or
    /// otherwise mutate them.
    #[test]
    fn test_rewrite_leaves_builtin_call_target_untouched() {
        let mut target = HirCallTarget::Builtin(BuiltinId::new(4));
        let mut ids = NodeIdAllocator::new(0);
        with_full_rewrite(&mut ids, false, false, true, |rw| {
            rw.visit_call_target(&mut target)
        });
        assert!(matches!(target, HirCallTarget::Builtin(id) if id == BuiltinId::new(4)));
    }

    #[test]
    fn test_rewrite_retargets_catch_clause_exception_types() {
        let mut clause = HirCatchClause {
            exception_types: vec![HirType::User(tid(3)), HirType::I32],
            variable: LocalId::new(0),
            variable_name: "e".to_string(),
            body: HirBlock::empty(Span::dummy()),
            span: Span::dummy(),
            frame_field: None,
            binding_owned: false,
        };
        let mut ids = NodeIdAllocator::new(0);
        with_full_rewrite(&mut ids, false, false, true, |rw| {
            rw.visit_catch_clause(&mut clause)
        });
        assert_eq!(clause.exception_types[0], HirType::User(tid(11)));
        assert_eq!(clause.exception_types[1], HirType::I32);
    }

    #[test]
    fn test_rewrite_retargets_struct_pattern_class_id_recursively() {
        let mut arm = HirMatchArm {
            pattern: HirPattern::Struct {
                class_id: tid(3),
                fields: vec![(
                    0,
                    HirPattern::Struct {
                        class_id: tid(3),
                        fields: Vec::new(),
                    },
                )],
            },
            guard: None,
            body: dummy_expr(HirType::Unit),
            span: Span::dummy(),
        };
        let mut ids = NodeIdAllocator::new(0);
        with_full_rewrite(&mut ids, false, false, true, |rw| {
            rw.visit_match_arm(&mut arm)
        });
        let HirPattern::Struct { class_id, fields } = &arm.pattern else {
            unreachable!("test fixture built a Struct pattern above");
        };
        assert_eq!(*class_id, tid(11));
        let HirPattern::Struct {
            class_id: nested_id,
            ..
        } = &fields[0].1
        else {
            unreachable!("test fixture nested a Struct sub-pattern above");
        };
        assert_eq!(
            *nested_id,
            tid(11),
            "the nested sub-pattern's class id must remap too"
        );
    }

    #[test]
    fn test_rewrite_retargets_enum_variant_pattern_enum_ty() {
        let mut arm = HirMatchArm {
            pattern: HirPattern::EnumVariant {
                enum_ty: tid(3),
                variant_index: 0,
                discriminant: 0,
                bindings: Vec::new(),
            },
            guard: None,
            body: dummy_expr(HirType::Unit),
            span: Span::dummy(),
        };
        let mut ids = NodeIdAllocator::new(0);
        with_full_rewrite(&mut ids, false, false, true, |rw| {
            rw.visit_match_arm(&mut arm)
        });
        let HirPattern::EnumVariant { enum_ty, .. } = &arm.pattern else {
            unreachable!("test fixture built an EnumVariant pattern above");
        };
        assert_eq!(*enum_ty, tid(11));
    }

    #[test]
    fn test_rewrite_retargets_or_pattern_sub_patterns() {
        let mut arm = HirMatchArm {
            pattern: HirPattern::Or(vec![
                HirPattern::EnumVariant {
                    enum_ty: tid(3),
                    variant_index: 0,
                    discriminant: 0,
                    bindings: Vec::new(),
                },
                HirPattern::Wildcard,
            ]),
            guard: None,
            body: dummy_expr(HirType::Unit),
            span: Span::dummy(),
        };
        let mut ids = NodeIdAllocator::new(0);
        with_full_rewrite(&mut ids, false, false, true, |rw| {
            rw.visit_match_arm(&mut arm)
        });
        let HirPattern::Or(subs) = &arm.pattern else {
            unreachable!("test fixture built an Or pattern above");
        };
        let HirPattern::EnumVariant { enum_ty, .. } = &subs[0] else {
            unreachable!("test fixture built an EnumVariant sub-pattern above");
        };
        assert_eq!(*enum_ty, tid(11));
        assert!(matches!(subs[1], HirPattern::Wildcard));
    }

    #[test]
    fn test_rewrite_retargets_resource_decl_ty() {
        let mut resource = HirResourceDecl {
            local: LocalId::new(0),
            name: "r".to_string(),
            ty: HirType::User(tid(3)),
            init: dummy_expr(HirType::User(tid(3))),
            span: Span::dummy(),
        };
        let mut ids = NodeIdAllocator::new(0);
        with_full_rewrite(&mut ids, false, false, true, |rw| {
            rw.visit_resource_decl(&mut resource)
        });
        assert_eq!(resource.ty, HirType::User(tid(11)));
    }

    // ── visit_expr: allocation / operator / cast / call-adjacent fields ─

    #[test]
    fn test_rewrite_retargets_heap_alloc_ty() {
        let mut expr = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::User(tid(3)),
            HirExprKind::HeapAlloc(crate::HirAllocation {
                ctor: Default::default(),
                ty: tid(3),
                args: Vec::new(),
                strategy: HirAllocStrategy::default(),
                unwind: Default::default(),
                escape: Default::default(),
            }),
        );
        let mut ids = NodeIdAllocator::new(0);
        with_full_rewrite(&mut ids, false, false, true, |rw| rw.visit_expr(&mut expr));
        assert_eq!(expr.ty, HirType::User(tid(11)));
        let HirExprKind::HeapAlloc(a) = &expr.kind else {
            unreachable!("test fixture built a HeapAlloc above");
        };
        assert_eq!(a.ty, tid(11));
    }

    #[test]
    fn test_rewrite_retargets_arena_alloc_ty() {
        let mut expr = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::User(tid(3)),
            HirExprKind::ArenaAlloc(crate::HirArenaAllocation {
                ty: tid(3),
                args: Vec::new(),
                arena: ArenaId::new(0),
                strategy: HirAllocStrategy::ArenaBump,
                unwind: Default::default(),
                finalizer: None,
            }),
        );
        let mut ids = NodeIdAllocator::new(0);
        with_full_rewrite(&mut ids, false, false, true, |rw| rw.visit_expr(&mut expr));
        let HirExprKind::ArenaAlloc(a) = &expr.kind else {
            unreachable!("test fixture built an ArenaAlloc above");
        };
        assert_eq!(a.ty, tid(11));
    }

    #[test]
    fn test_rewrite_retargets_struct_init_ty() {
        let mut expr = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::User(tid(3)),
            HirExprKind::StructInit(crate::HirStructInit {
                ty: tid(3),
                fields: Vec::new(),
                name_span: Span::dummy(),
            }),
        );
        let mut ids = NodeIdAllocator::new(0);
        with_full_rewrite(&mut ids, false, false, true, |rw| rw.visit_expr(&mut expr));
        let HirExprKind::StructInit(s) = &expr.kind else {
            unreachable!("test fixture built a StructInit above");
        };
        assert_eq!(s.ty, tid(11));
    }

    #[test]
    fn test_rewrite_retargets_malloc_array_elem_ty() {
        let mut expr = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Unit,
            HirExprKind::MallocArray(crate::HirMallocArray {
                elem: HirType::User(tid(3)),
                count: Box::new(dummy_expr(HirType::I32)),
                strategy: HirAllocStrategy::default(),
                runtime_check: MallocRuntimeCheck::default(),
                zero_data: false,
                supersedes: None,
            }),
        );
        let mut ids = NodeIdAllocator::new(0);
        with_full_rewrite(&mut ids, false, false, true, |rw| rw.visit_expr(&mut expr));
        let HirExprKind::MallocArray(m) = &expr.kind else {
            unreachable!("test fixture built a MallocArray above");
        };
        assert_eq!(m.elem, HirType::User(tid(11)));
    }

    #[test]
    fn test_rewrite_retargets_enum_ctor_enum_ty() {
        let mut expr = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::User(tid(3)),
            HirExprKind::EnumCtor {
                enum_ty: tid(3),
                variant_index: 0,
                discriminant: 0,
                payload: Vec::new(),
            },
        );
        let mut ids = NodeIdAllocator::new(0);
        with_full_rewrite(&mut ids, false, false, true, |rw| rw.visit_expr(&mut expr));
        let HirExprKind::EnumCtor { enum_ty, .. } = &expr.kind else {
            unreachable!("test fixture built an EnumCtor above");
        };
        assert_eq!(*enum_ty, tid(11));
    }

    #[test]
    fn test_rewrite_retargets_scoped_path_namespace() {
        let mut expr = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::User(tid(3)),
            HirExprKind::ScopedPath {
                namespace: tid(3),
                name: "Variant".to_string(),
            },
        );
        let mut ids = NodeIdAllocator::new(0);
        with_full_rewrite(&mut ids, false, false, true, |rw| rw.visit_expr(&mut expr));
        let HirExprKind::ScopedPath { namespace, .. } = &expr.kind else {
            unreachable!("test fixture built a ScopedPath above");
        };
        assert_eq!(*namespace, tid(11));
    }

    #[test]
    fn test_rewrite_retargets_cast_to_type() {
        let mut expr = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::User(tid(3)),
            HirExprKind::Cast(crate::HirCastExpr {
                expr: Box::new(dummy_expr(HirType::I32)),
                to: HirType::User(tid(3)),
                kind: CastKind::Reinterpret,
                signedness: Default::default(),
                narrowing_fit: Default::default(),
            }),
        );
        let mut ids = NodeIdAllocator::new(0);
        with_full_rewrite(&mut ids, false, false, true, |rw| rw.visit_expr(&mut expr));
        let HirExprKind::Cast(c) = &expr.kind else {
            unreachable!("test fixture built a Cast above");
        };
        assert_eq!(c.to, HirType::User(tid(11)));
    }

    #[test]
    fn test_rewrite_retargets_type_check_against() {
        let mut expr = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Bool,
            HirExprKind::TypeCheck(crate::HirTypeCheck {
                expr: Box::new(dummy_expr(HirType::User(tid(3)))),
                against: tid(3),
            }),
        );
        let mut ids = NodeIdAllocator::new(0);
        with_full_rewrite(&mut ids, false, false, true, |rw| rw.visit_expr(&mut expr));
        let HirExprKind::TypeCheck(t) = &expr.kind else {
            unreachable!("test fixture built a TypeCheck above");
        };
        assert_eq!(t.against, tid(11));
    }

    #[test]
    fn test_rewrite_retargets_string_literal_via_sid_map() {
        let mut expr = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::String,
            HirExprKind::StringLiteral(StringId::new(2)),
        );
        let mut ids = NodeIdAllocator::new(0);
        with_full_rewrite(&mut ids, false, true, true, |rw| rw.visit_expr(&mut expr));
        let HirExprKind::StringLiteral(sid) = &expr.kind else {
            unreachable!("test fixture built a StringLiteral above");
        };
        assert_eq!(*sid, StringId::new(9));
    }

    /// A `StringId` in *pattern* position is the same build-relative id as one
    /// in expression position, and rides the same map. Left unmapped, a stdlib
    /// arm compares the scrutinee against whichever string inherited the slot
    /// in the merged interner — a wrong answer with a green build.
    #[test]
    fn test_rewrite_retargets_string_pattern_via_sid_map() {
        let mut arm = crate::HirMatchArm {
            pattern: HirPattern::StringLiteral {
                value: StringId::new(2),
                scrutinee_nullable: false,
            },
            guard: None,
            body: HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::I32,
                HirExprKind::IntLiteral(0),
            ),
            span: Span::dummy(),
        };
        let mut ids = NodeIdAllocator::new(0);
        with_full_rewrite(&mut ids, false, true, true, |rw| {
            rw.visit_match_arm(&mut arm)
        });
        let HirPattern::StringLiteral { value, .. } = &arm.pattern else {
            unreachable!("test fixture built a StringLiteral pattern above");
        };
        assert_eq!(*value, StringId::new(9));
    }

    #[test]
    fn test_rewrite_retargets_match_type_arms_when_enabled() {
        let mut expr = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Unit,
            HirExprKind::MatchType(crate::HirMatchType {
                scrutinee_ty: HirType::User(tid(3)),
                arms: vec![crate::HirMatchTypeArm {
                    pattern: HirMatchTypePattern::Exact(HirType::User(tid(3))),
                    body: dummy_expr(HirType::Unit),
                    unsupported: None,
                }],
            }),
        );
        let mut ids = NodeIdAllocator::new(0);
        with_full_rewrite(&mut ids, false, false, true, |rw| rw.visit_expr(&mut expr));
        let HirExprKind::MatchType(mt) = &expr.kind else {
            unreachable!("test fixture built a MatchType above");
        };
        assert_eq!(mt.scrutinee_ty, HirType::User(tid(11)));
        let HirMatchTypePattern::Exact(exact) = &mt.arms[0].pattern else {
            unreachable!("test fixture built an Exact arm pattern above");
        };
        assert_eq!(*exact, HirType::User(tid(11)));
    }

    /// `rewrite_match_arms: false` (the substitution config) rewrites the
    /// scrutinee unconditionally but leaves the arm patterns for a later
    /// per-arm resolution — proves the toggle actually gates the loop
    /// rather than being dead configuration.
    #[test]
    fn test_rewrite_leaves_match_type_arms_untouched_when_disabled() {
        let mut expr = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Unit,
            HirExprKind::MatchType(crate::HirMatchType {
                scrutinee_ty: HirType::User(tid(3)),
                arms: vec![crate::HirMatchTypeArm {
                    pattern: HirMatchTypePattern::Exact(HirType::User(tid(3))),
                    body: dummy_expr(HirType::Unit),
                    unsupported: None,
                }],
            }),
        );
        let mut ids = NodeIdAllocator::new(0);
        with_full_rewrite(&mut ids, false, false, false, |rw| rw.visit_expr(&mut expr));
        let HirExprKind::MatchType(mt) = &expr.kind else {
            unreachable!("test fixture built a MatchType above");
        };
        assert_eq!(
            mt.scrutinee_ty,
            HirType::User(tid(11)),
            "the scrutinee type rewrites unconditionally"
        );
        let HirMatchTypePattern::Exact(exact) = &mt.arms[0].pattern else {
            unreachable!("test fixture built an Exact arm pattern above");
        };
        assert_eq!(
            *exact,
            HirType::User(tid(3)),
            "arm patterns stay unrewritten when rewrite_match_arms is false"
        );
    }

    #[test]
    fn test_rewrite_retargets_refcount_inc_class_when_some() {
        let mut expr = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Unit,
            HirExprKind::RefcountInc {
                nullability: Default::default(),
                class_id: Some(tid(3)),
                inner: Box::new(dummy_expr(HirType::User(tid(3)))),
                atomicity: RefcountAtomicity::default(),
            },
        );
        let mut ids = NodeIdAllocator::new(0);
        with_full_rewrite(&mut ids, false, false, true, |rw| rw.visit_expr(&mut expr));
        let HirExprKind::RefcountInc { class_id, .. } = &expr.kind else {
            unreachable!("test fixture built a RefcountInc above");
        };
        assert_eq!(*class_id, Some(tid(11)));
    }

    #[test]
    fn test_rewrite_leaves_refcount_dec_none_class_untouched() {
        let mut expr = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Unit,
            HirExprKind::RefcountDec {
                nullability: Default::default(),
                class_id: None,
                inner: Box::new(dummy_expr(HirType::Unit)),
                atomicity: RefcountAtomicity::default(),
            },
        );
        let mut ids = NodeIdAllocator::new(0);
        with_full_rewrite(&mut ids, false, false, true, |rw| rw.visit_expr(&mut expr));
        let HirExprKind::RefcountDec { class_id, .. } = &expr.kind else {
            unreachable!("test fixture built a RefcountDec above");
        };
        assert_eq!(*class_id, None);
    }

    #[test]
    fn test_rewrite_retargets_coro_create_frame_type_and_resume_fid() {
        let mut expr = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Unit,
            HirExprKind::CoroCreate(crate::HirCoroCreate {
                resume: FunctionId::new(5),
                frame_type: tid(3),
                args: Vec::new(),
            }),
        );
        let mut ids = NodeIdAllocator::new(0);
        with_full_rewrite(&mut ids, true, false, true, |rw| rw.visit_expr(&mut expr));
        let HirExprKind::CoroCreate(cc) = &expr.kind else {
            unreachable!("test fixture built a CoroCreate above");
        };
        assert_eq!(cc.frame_type, tid(11));
        assert_eq!(cc.resume, FunctionId::new(20));
    }

    #[test]
    fn test_rewrite_retargets_fn_value_via_fid_map() {
        let mut expr = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Unit,
            HirExprKind::FnValue(FunctionId::new(5)),
        );
        let mut ids = NodeIdAllocator::new(0);
        with_full_rewrite(&mut ids, true, false, true, |rw| rw.visit_expr(&mut expr));
        let HirExprKind::FnValue(fid) = &expr.kind else {
            unreachable!("test fixture built an FnValue above");
        };
        assert_eq!(*fid, FunctionId::new(20));
    }

    #[test]
    fn test_rewrite_retargets_closure_fid_and_capture_types() {
        let mut expr = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Unit,
            HirExprKind::Closure(crate::HirClosure {
                escape: Default::default(),
                fid: FunctionId::new(5),
                captures: vec![Capture {
                    source: CaptureSource::Local(LocalId::new(0)),
                    ty: HirType::User(tid(3)),
                    mode: CaptureMode::ByValueCopy,
                    refcount_on_capture: false,
                }],
                env_tier: EnvTier::Stack,
            }),
        );
        let mut ids = NodeIdAllocator::new(0);
        with_full_rewrite(&mut ids, true, false, true, |rw| rw.visit_expr(&mut expr));
        let HirExprKind::Closure(c) = &expr.kind else {
            unreachable!("test fixture built a Closure above");
        };
        assert_eq!(c.fid, FunctionId::new(20));
        assert_eq!(c.captures[0].ty, HirType::User(tid(11)));
    }
}
