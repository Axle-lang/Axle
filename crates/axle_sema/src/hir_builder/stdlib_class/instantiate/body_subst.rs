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
use axle_hir::visitor::HirVisitMut;
use axle_hir::{
    HirCallTarget, HirExpr, HirExprKind, HirNodeId, HirStmt, HirType, NodeIdAllocator, TypeId,
};

use super::subst::{remap_user_id, substitute};

/// Combined `TypeParam → args[i]` and `User(template) → User(instance)`
/// rewriter that walks an entire method body.
///
/// The `id_offset` field renumbers `HirNodeId`s as nodes are visited:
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
}

impl<'a> HirVisitMut for BodySubstituter<'a> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        expr.id = self.fresh_id();
        expr.ty = self.rewrite_ty(&expr.ty);
        // `Field { origin }` carries the defining class's `TypeId`.
        // Codegen reads the layout off `origin` to compute the GEP
        // offset; an unsubstituted origin still points at the
        // template's slot list (which carries TypeParam fields), so
        // any cloned body that touches `this.<field>` segfaults at
        // run time when codegen GEPs through the wrong layout. Same
        // applies to `HeapAlloc.ty` / `StackAlloc.ty` etc.
        match &mut expr.kind {
            HirExprKind::Field(f) if f.origin == self.template_id => {
                f.origin = self.instance_id;
            }
            HirExprKind::SafeField(f) if f.origin == self.template_id => {
                f.origin = self.instance_id;
            }
            HirExprKind::HeapAlloc(a)
            | HirExprKind::StackAlloc(a)
            | HirExprKind::SharedAlloc(a)
                if a.ty == self.template_id =>
            {
                a.ty = self.instance_id;
            }
            HirExprKind::ArenaAlloc(a) if a.ty == self.template_id => {
                a.ty = self.instance_id;
            }
            HirExprKind::StructInit(s) if s.ty == self.template_id => {
                s.ty = self.instance_id;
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
            _ => {}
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

    fn visit_stmt(&mut self, stmt: &mut HirStmt) {
        // Statements that carry a declared `let x : T = init;` type
        // need the annotation rewritten too — the inner expression
        // walk (`visit_expr`) already retypes `init`.
        if let axle_hir::stmt::HirStmtKind::VariableDecl(decl) = &mut stmt.kind {
            decl.ty = self.rewrite_ty(&decl.ty);
        }
        axle_hir::visitor::walk_hir_stmt_mut(self, stmt);
    }

    fn visit_call_target(&mut self, target: &mut HirCallTarget) {
        // `Method { class, method }` keeps the receiver's TypeId
        // intact through the body clone. Without this rewrite,
        // `this.helper(...)` inside the template body keeps
        // pointing at `template_id`'s method_tables — codegen
        // resolves to the unsubstituted template fid, which is
        // skipped at body-emit time (carries `TypeParam(i)`),
        // producing a linker undefined-symbol on the template's
        // mangled name. `Function(fid)` and `Builtin(_)` carry
        // no class id and stay untouched.
        if let HirCallTarget::Method { class, .. } = target {
            if *class == self.template_id {
                *class = self.instance_id;
            }
        }
    }
}
