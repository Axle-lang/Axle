//! [`HirTypeIdRewrite`] — the shared exhaustive walker that rewrites every
//! type id, function id and interned string a body embeds.

use axle_hir_core::ids::{FunctionId, StringId, TypeId};
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::ArrayElementCleanup;

use crate::expr::HirLValue;
use crate::expr::{HirCallTarget, HirExpr, HirExprKind, HirMatchArm, HirMatchTypePattern};
use crate::pattern::HirPattern;
use crate::program::NodeIdAllocator;
use crate::stmt::HirStmt;
use crate::stmt::{HirCatchClause, HirStmtKind};
use crate::visitor::{self, HirVisitMut};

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
    /// Retarget a raw [`TypeId`] (a ground class/enum id field).
    pub map_tid: &'a dyn Fn(TypeId) -> TypeId,
    /// Retarget a full [`HirType`] (may carry `TypeParam` / nested user ids).
    pub map_ty: &'a dyn Fn(&HirType) -> HirType,
    /// Retarget a [`FunctionId`] (identity when the caller has no fn map).
    pub map_fid: &'a dyn Fn(FunctionId) -> FunctionId,
    /// Retarget an interned [`StringId`] (identity when there is no string
    /// map).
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

    /// Retarget the element-dtor class id an [`ArrayElementCleanup`] carries.
    /// Shared by the `FreeArray` and `ReclaimSlot` statement arms — both
    /// embed the same cleanup, so both must remap it in lock-step.
    fn remap_array_cleanup(&self, cleanup: &mut ArrayElementCleanup) {
        match cleanup {
            ArrayElementCleanup::RefcountDec(Some(t), _)
            | ArrayElementCleanup::DtorThenFree(t)
            | ArrayElementCleanup::TraitObject(t)
            | ArrayElementCleanup::ValueDtor(t) => *t = self.tid(*t),
            // `FreeString` carries no class id (a bare `string`); `WeakDec`
            // carries none either (a weak drop needs no dtor lookup), nor does
            // `FreeBuffer` (an inner buffer has no destructor) and `CancelTask` (the
            // row of the task knows how to release its result).
            ArrayElementCleanup::RefcountDec(None, _)
            | ArrayElementCleanup::None
            | ArrayElementCleanup::WeakDec
            | ArrayElementCleanup::FreeString
            | ArrayElementCleanup::FreeBuffer
            | ArrayElementCleanup::CancelTask => {}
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
            // The interner id is build-relative like an expression string
            // literal's, retargeted through the same map: a stdlib-relative id
            // surviving into user HIR materialises whichever string inherited the
            // slot, so the arm compares the wrong text with nothing red.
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
            | HirExprKind::SharedAlloc(a) => {
                a.ty = self.tid(a.ty);
                let remapped = a.ctor_fid.map(|fid| (self.map_fid)(fid));
                a.set_ctor_fid(remapped);
            }
            HirExprKind::ArenaAlloc(a) => {
                a.ty = self.tid(a.ty);
                let remapped = a.ctor_fid.map(|fid| (self.map_fid)(fid));
                a.set_ctor_fid(remapped);
            }

            // A prefetch annotates nothing: its address expression carries
            // whatever types it carries, and the descent walk reaches it.
            HirExprKind::Prefetch(_) => {}
            HirExprKind::StructInit(s) => s.ty = self.tid(s.ty),
            HirExprKind::NewArray(m) => m.elem = self.ty(&m.elem),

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
            | HirExprKind::Await(_)
            | HirExprKind::HandleIsDone(_)
            | HirExprKind::HandleIsAlive(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Error => {}
        }
        visitor::walk_hir_expr_mut(self, expr);
    }

    fn visit_stmt(&mut self, stmt: &mut HirStmt) {
        match &mut stmt.kind {
            HirStmtKind::VariableDecl(d) => d.ty = self.ty(&d.ty),
            HirStmtKind::StackDtor { class, .. } => *class = self.tid(*class),
            // A handle teardown addresses the class's `close` by `FunctionId`, so a
            // monomorphised instance body must retarget it the way `SuperCall`
            // retargets its base ctor. Drop-insertion runs after monomorphisation,
            // so this arm is defensive — a template body carries no such node.
            HirStmtKind::CloseStdlibHandle { teardown, .. } => {
                *teardown = (self.map_fid)(*teardown)
            }
            HirStmtKind::DropOwnedObject { class_id, .. } => self.tid_opt(class_id),
            HirStmtKind::DropTraitObject { trait_id, .. } => *trait_id = self.tid(*trait_id),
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
            // types and co-owned class ids; a stale `TypeParam` / template
            // `class_id` in an instance body would GEP or destruct the wrong
            // layout on the env-free path (silent miscompile).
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
            | HirStmtKind::Synchronized(_)
            | HirStmtKind::Defer(_)
            | HirStmtKind::Free(_)
            | HirStmtKind::StringFree(_)
            | HirStmtKind::CancelFutureHandle { .. }
            | HirStmtKind::DropArray { .. }
            | HirStmtKind::Block(_)
            | HirStmtKind::LeaveTry(_)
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
}

#[cfg(test)]
mod tests;
