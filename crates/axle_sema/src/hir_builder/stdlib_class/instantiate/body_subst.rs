//! Type substitution inside a generic-class method body.
//!
//! Walks every `HirExpr` / `HirStmt` in the body and rewrites the
//! types they carry:
//!
//!   - `TypeParam(i)` → `args[i]`
//!   - `User(template_id)` → `User(instance_id)`
//!
//! Used by [`super::method_clone::clone_method_for_instance`] to
//! produce a concrete-typed body for each generic class instantiation
//! (`class Box<T> { fn get() : T { ... } }`). Applies to any generic
//! class with a real body — user-defined ones and the pure-Axle stdlib
//! collections (`ArrayList` / `HashSet` / `HashMap`); a class whose
//! methods are all `@link_name` / `native fn` has no body to walk.

use axle_hir::expr::HirLValue;
use axle_hir::stmt::{ArrayElementCleanup, HirCatchClause, HirResourceDecl, HirStmtKind};
use axle_hir::visitor::HirVisitMut;
use axle_hir::{
    HirCallTarget, HirExpr, HirExprKind, HirMatchArm, HirNodeId, HirPattern, HirStmt, HirType,
    NodeIdAllocator, TypeId,
};

use super::match_type_fold::MatchTypeInstFailure;
use super::subst::{remap_user_id, substitute};

/// Combined `TypeParam → args[i]` and `User(template) → User(instance)`
/// rewriter that walks an entire method body.
///
/// The `ids` allocator mints fresh `HirNodeId`s as nodes are visited:
/// each cloned subtree must own a unique id range so program-wide
/// uniqueness invariants (used by codegen's per-node caches and
/// sema's borrow tracking) survive the duplication.
pub(super) struct BodySubstituter<'a> {
    pub(super) args: &'a [HirType],
    pub(super) template_id: TypeId,
    pub(super) instance_id: TypeId,
    /// Mints fresh `HirNodeId`s for the cloned subtree. Caller seeds
    /// it from the lowering-phase counter (`ctx.next_hir_node_id()`)
    /// and reads the high-water mark back after the walk.
    pub(super) ids: &'a mut NodeIdAllocator,
    /// `match type` resolutions that failed at this instantiation, drained
    /// into `ctx.err` by the caller (the substituter cannot reach the sink).
    pub(super) failures: Vec<MatchTypeInstFailure>,
}

impl<'a> BodySubstituter<'a> {
    /// Apply both substitutions (`TypeParam(i) → args[i]` and
    /// `User(template_id) → User(instance_id)`) to a single
    /// type. Exposed to `method_clone` so it can rewrite the
    /// per-function annotations (`HirLocal.ty`) that the
    /// HIR-visitor walk doesn't reach.
    pub(super) fn rewrite_ty(&self, ty: &HirType) -> HirType {
        remap_user_id(
            &substitute(ty, self.args),
            self.template_id,
            self.instance_id,
        )
    }

    fn fresh_id(&mut self) -> HirNodeId {
        self.ids.fresh()
    }

    /// Retarget a raw `TypeId` from the template to the instance (ground
    /// `TypeId`s carry no `TypeParam`, so this is the analogue of
    /// `rewrite_ty` for the non-`HirType` id fields).
    fn tid(&self, id: TypeId) -> TypeId {
        if id == self.template_id {
            self.instance_id
        } else {
            id
        }
    }

    /// Retarget the element-dtor class id of a `FreeArray` cleanup.
    fn remap_array_cleanup(&self, cleanup: &mut ArrayElementCleanup) {
        match cleanup {
            ArrayElementCleanup::RefcountDec(Some(t)) | ArrayElementCleanup::DtorThenFree(t) => {
                *t = self.tid(*t)
            }
            // `FreeString` carries no class id (a bare `string`), so there is
            // nothing to retarget.
            ArrayElementCleanup::RefcountDec(None)
            | ArrayElementCleanup::None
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

impl<'a> HirVisitMut for BodySubstituter<'a> {
    fn visit_stmt(&mut self, stmt: &mut HirStmt) {
        // Exhaustive (no `_`, mirror of `body_remap::StdlibBodyRemapper`):
        // a compiler-inserted cleanup / control statement separately stamps
        // the class / element / enum id of the value it acts on; the inner
        // expression walk (`visit_expr`) retypes sub-expressions but never
        // these annotations. A `let x : T` type and an `ArrayFill` element
        // type need full `rewrite_ty` (they may be `TypeParam`); the raw
        // `TypeId` fields only retarget when they name the template.
        match &mut stmt.kind {
            HirStmtKind::VariableDecl(decl) => decl.ty = self.rewrite_ty(&decl.ty),
            HirStmtKind::StackDtor { class, .. } => *class = self.tid(*class),
            HirStmtKind::DropOwnedObject { class_id, .. } => {
                if matches!(class_id, Some(c) if *c == self.template_id) {
                    *class_id = Some(self.instance_id);
                }
            }
            HirStmtKind::DropEnumPayload { enum_ty, .. } => *enum_ty = self.tid(*enum_ty),
            HirStmtKind::FreeArray {
                element_cleanup, ..
            } => self.remap_array_cleanup(element_cleanup),
            HirStmtKind::ArrayFill(af) => af.elem_ty = self.rewrite_ty(&af.elem_ty),
            HirStmtKind::ArrayCopy(ac) => ac.elem_ty = self.rewrite_ty(&ac.elem_ty),
            HirStmtKind::Throw(t) => {
                if matches!(t.thrown_class, Some(c) if c == self.template_id) {
                    t.thrown_class = Some(self.instance_id);
                }
            }
            // `super(args)` `base_ctor` is a `FunctionId` resolved against
            // the user program at synthesis (not a type), so it is invariant
            // across the per-instance substitution.
            // `ReclaimSlot` is inserted *after* this substitution runs (its
            // `cleanup` class ids are already computed from the concrete
            // element type), so it never appears here — the `place` sub-expr
            // would ride `walk_hir_stmt_mut` regardless.
            HirStmtKind::SuperCall(_)
            | HirStmtKind::Expression(_)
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

    fn visit_expr(&mut self, expr: &mut HirExpr) {
        // Resolve `match type` now that the scrutinee is concrete: pick
        // the matching arm (exact type first, then `_`) and splice its
        // body in place of the node. The splice then falls through the id
        // / type rewrite below and is descended into by the walk, so the
        // chosen body is itself substituted — and the discarded arms are
        // dropped. The resolution loops, so an arm body that is *itself*
        // a `match type` (nested dispatch) is collapsed in the same step
        // rather than surviving the single fold. Codegen therefore never
        // sees a `MatchType` whose scrutinee resolved to a concrete type
        // with a matching arm.
        super::match_type_fold::fold(self, expr);

        expr.id = self.fresh_id();
        expr.ty = self.rewrite_ty(&expr.ty);
        // `Field { origin }` carries the defining class's `TypeId`.
        // Codegen reads the layout off `origin` to compute the GEP
        // offset; an unsubstituted origin still points at the
        // template's slot list (which carries TypeParam fields), so
        // any cloned body that touches `this.<field>` segfaults at
        // run time when codegen GEPs through the wrong layout. Same
        // applies to `HeapAlloc.ty` / `StackAlloc.ty` etc.
        let template = self.template_id;
        let instance = self.instance_id;
        // Exhaustive on purpose (no `_` arm): a new `HirExprKind`
        // carrying an embedded `TypeId` / `HirType` must break
        // compilation here so its substitution is considered, mirroring
        // the dispatcher-exhaustiveness contract (CONV-003/028). The
        // outer `expr.ty` rewrite above covers the common case; these
        // arms catch the type annotations the visitor's `walk` can't
        // reach. Variants with nothing embedded carry an empty body.
        match &mut expr.kind {
            HirExprKind::Field(f) | HirExprKind::SafeField(f) => {
                if f.origin == template {
                    f.origin = instance;
                }
            }
            HirExprKind::HeapAlloc(a)
            | HirExprKind::StackAlloc(a)
            | HirExprKind::SharedAlloc(a) => {
                if a.ty == template {
                    a.ty = instance;
                }
            }
            HirExprKind::ArenaAlloc(a) => {
                if a.ty == template {
                    a.ty = instance;
                }
            }
            HirExprKind::StructInit(s) => {
                if s.ty == template {
                    s.ty = instance;
                }
            }
            // `malloc<T>(n)` — the element type drives the per-slot
            // sizeof at codegen. Without this rewrite, a generic
            // body's `malloc<K>(n)` keeps `K = TypeParam(0)` on the
            // clone, codegen maps that to an `i8` placeholder, and
            // every cloned alloc gets sizeof(i8) = 1 byte per
            // element instead of sizeof(substituted-K). The outer
            // `expr.ty` (HeapOwned(Array<K>)) is rewritten by the
            // generic walker above; this catches the embedded
            // element type that the visitor's `walk` doesn't reach.
            HirExprKind::MallocArray(m) => {
                m.elem = self.rewrite_ty(&m.elem);
            }
            // `CmpBinary.unified_ty` is the sema-stamped common operand
            // type codegen reads to pick the int-vs-float compare path
            // (`cmp` in `ops/cmp.rs`). The visitor retypes the operand
            // expressions but never reaches this embedded annotation, so
            // a generic `a == b` over `T = f64` keeps `unified_ty` at
            // `TypeParam(0)`; codegen then takes the integer branch and
            // calls `into_int_value()` on a float value. Substitute it so
            // a float type-arg routes through `fcmp`.
            HirExprKind::CmpBinary(c) => {
                c.unified_ty = self.rewrite_ty(&c.unified_ty);
            }
            // `Enum::Variant` / `Namespace::name` carry the enclosing
            // type id; an instantiation of a generic class never names
            // the template's own id here (the template is a class, not
            // an enum), so the embedded id needs no remap — but the
            // payload sub-expressions are reached by the descent walk.
            HirExprKind::EnumCtor { enum_ty, .. } => {
                if *enum_ty == template {
                    *enum_ty = instance;
                }
            }
            HirExprKind::ScopedPath { namespace, .. } => {
                if *namespace == template {
                    *namespace = instance;
                }
            }
            // `expr as T` — the target type is an embedded annotation
            // codegen reads to pick the conversion; a generic `x as T`
            // must carry the substituted type, not `TypeParam(i)`.
            HirExprKind::Cast(c) => {
                c.to = self.rewrite_ty(&c.to);
            }
            // `expr is T` — the checked-against id drives the RTTI
            // compare; remap it when it names the template.
            HirExprKind::TypeCheck(t) => {
                if t.against == template {
                    t.against = instance;
                }
            }
            // A `match type` that survived the resolution at the top of
            // this method (no arm matched, or a nested abstract scrutinee)
            // keeps its scrutinee substituted; its arm bodies are reached
            // by the descent walk.
            HirExprKind::MatchType(mt) => {
                mt.scrutinee_ty = self.rewrite_ty(&mt.scrutinee_ty);
            }
            // A refcount inc/dec on a stored owned/`Shared` value carries the
            // class id codegen needs for the destructor lookup — retarget it
            // when it names the template.
            HirExprKind::RefcountInc { class_id, .. }
            | HirExprKind::RefcountDec { class_id, .. } => {
                if matches!(class_id, Some(c) if *c == template) {
                    *class_id = Some(instance);
                }
            }
            // `CoroCreate` carries its synthesised frame class id.
            HirExprKind::CoroCreate(cc) => {
                if cc.frame_type == template {
                    cc.frame_type = instance;
                }
            }
            // The remaining variants embed no `TypeId` / `HirType`
            // annotation beyond `expr.ty` (already rewritten) and their
            // sub-expressions (reached by `walk_hir_expr_mut` below).
            HirExprKind::IntLiteral(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::StringLiteral(_)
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

    fn visit_lvalue(&mut self, lvalue: &mut HirLValue) {
        if let HirLValue::Field { origin, .. } = lvalue {
            if *origin == self.template_id {
                *origin = self.instance_id;
            }
        }
        axle_hir::visitor::walk_hir_lvalue_mut(self, lvalue);
    }

    fn visit_call_target(&mut self, target: &mut HirCallTarget) {
        // Every target that embeds a `TypeId` naming the template must
        // retarget to the instance through the body clone:
        //
        //   - `Method { class }` — `this.helper(...)`: an unsubstituted
        //     `class` resolves codegen to the template fid, which is
        //     skipped at body-emit time (it still carries `TypeParam`),
        //     producing a linker undefined-symbol on the template's
        //     mangled name.
        //   - `Constructor(class)` — `Foo(args)` building the class
        //     inside its own generic body: codegen reads this `TypeId`
        //     to drive the heap allocation / layout
        //     (`allocation::heap_alloc`). Left on the template, the alloc
        //     uses the template layout (TypeParam fields) and GEPs go
        //     through the wrong offsets at run time.
        //   - `TraitMethod { trait_id }` — same retargeting when the
        //     trait id names the template.
        //
        // Exhaustive on purpose (no `_`): a new `HirCallTarget` carrying
        // a `TypeId` must break compilation here so its retargeting is
        // considered (CONV-003/028), mirroring `visit_expr`.
        match target {
            HirCallTarget::Method { class, .. } if *class == self.template_id => {
                *class = self.instance_id;
            }
            HirCallTarget::Constructor(class) if *class == self.template_id => {
                *class = self.instance_id;
            }
            HirCallTarget::TraitMethod { trait_id, .. } if *trait_id == self.template_id => {
                *trait_id = self.instance_id;
            }
            // Targets whose embedded `TypeId` (if any) does not name the
            // template, and the id-free targets — all inert, enumerated
            // so a future `TypeId`-bearing variant fails the build here.
            HirCallTarget::Method { .. }
            | HirCallTarget::Constructor(_)
            | HirCallTarget::TraitMethod { .. }
            | HirCallTarget::Function(_)
            | HirCallTarget::Builtin(_)
            | HirCallTarget::VectorBuiltin { .. }
            | HirCallTarget::Lambda(_)
            | HirCallTarget::Import(_) => {}
        }
    }

    fn visit_catch_clause(&mut self, clause: &mut HirCatchClause) {
        for t in &mut clause.exception_types {
            *t = self.rewrite_ty(t);
        }
        axle_hir::visitor::walk_hir_catch_clause_mut(self, clause);
    }

    fn visit_match_arm(&mut self, arm: &mut HirMatchArm) {
        self.remap_pattern(&mut arm.pattern);
        axle_hir::visitor::walk_hir_match_arm_mut(self, arm);
    }

    fn visit_resource_decl(&mut self, resource: &mut HirResourceDecl) {
        resource.ty = self.rewrite_ty(&resource.ty);
        axle_hir::visitor::walk_hir_resource_decl_mut(self, resource);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_hir::MethodId;

    const TEMPLATE: u32 = 1;
    const INSTANCE: u32 = 9;
    const OTHER: u32 = 2;

    /// Drive `visit_call_target` in isolation: a `BodySubstituter`
    /// pointed at `TEMPLATE → INSTANCE` rewrites `target` in place.
    fn retarget(target: &mut HirCallTarget) {
        let mut ids = NodeIdAllocator::new(0);
        let mut sub = BodySubstituter {
            args: &[],
            template_id: TypeId::new(TEMPLATE),
            instance_id: TypeId::new(INSTANCE),
            ids: &mut ids,
            failures: Vec::new(),
        };
        sub.visit_call_target(target);
    }

    #[test]
    fn test_visit_call_target_retargets_constructor_naming_template() {
        // `Foo(args)` inside `Foo<T>`'s own body: codegen reads this
        // `TypeId` for the alloc layout, so it must follow the instance.
        let mut t = HirCallTarget::Constructor(TypeId::new(TEMPLATE));
        retarget(&mut t);
        assert_eq!(t, HirCallTarget::Constructor(TypeId::new(INSTANCE)));
    }

    #[test]
    fn test_visit_call_target_retargets_method_naming_template() {
        let mut t = HirCallTarget::Method {
            class: TypeId::new(TEMPLATE),
            method: MethodId::new(0),
        };
        retarget(&mut t);
        assert_eq!(
            t,
            HirCallTarget::Method {
                class: TypeId::new(INSTANCE),
                method: MethodId::new(0),
            }
        );
    }

    #[test]
    fn test_visit_call_target_retargets_trait_method_naming_template() {
        let mut t = HirCallTarget::TraitMethod {
            trait_id: TypeId::new(TEMPLATE),
            method_index: 3,
        };
        retarget(&mut t);
        assert_eq!(
            t,
            HirCallTarget::TraitMethod {
                trait_id: TypeId::new(INSTANCE),
                method_index: 3,
            }
        );
    }

    #[test]
    fn test_visit_call_target_leaves_constructor_of_other_class() {
        // A `Constructor` naming a *different* class must stay put — only
        // the template's own id is rewritten.
        let mut t = HirCallTarget::Constructor(TypeId::new(OTHER));
        retarget(&mut t);
        assert_eq!(t, HirCallTarget::Constructor(TypeId::new(OTHER)));
    }

    #[test]
    fn test_visit_call_target_leaves_id_free_target() {
        let mut t = HirCallTarget::Function(axle_hir::FunctionId::new(7));
        retarget(&mut t);
        assert_eq!(t, HirCallTarget::Function(axle_hir::FunctionId::new(7)));
    }
}
