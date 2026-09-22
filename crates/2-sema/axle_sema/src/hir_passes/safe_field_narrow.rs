//! `obj?.field` → `obj.field` narrowing on a proven-non-null receiver.
//!
//! Pipeline role: a post-check HIR simplifier (a sibling of `peephole` /
//! `strength_reduce`). It rewrites `HirExprKind::SafeField` into
//! `HirExprKind::Field` — same receiver, field index, origin, load
//! attributes and result type — for every access whose receiver is
//! statically guaranteed non-null. Codegen's `mem::field::safe_field`
//! always emits an alloca + zero-init + three basic blocks + a null-check
//! branch + a reload; when the receiver can never be null that whole
//! guard is dead IR, and `obj?.field` is semantically identical to
//! `obj.field`. Narrowing the node lets codegen take the flat `field`
//! path instead.
//!
//! # The non-null proof (the miscompile boundary)
//!
//! Narrowing a receiver that CAN be null turns a runtime null-guard into
//! a null dereference — a miscompile, not a diagnostic. The rewrite fires
//! only when the receiver is *proven* non-null, and it reuses the single
//! trusted non-null fact the codebase already relies on:
//! [`HirType::is_nonnull_pointer`]. That predicate backs the `!nonnull`
//! load metadata `load_abi_attrs` stamps, so a value of one of Axle's
//! owning / borrowing pointer wrappers (`HeapOwned` / `HeapShared` /
//! `HeapWeak` / `Borrow` / `ArenaRef`) is already treated as never-null
//! throughout the back-end. A receiver of such a type covers the
//! trivially-safe cases — a `new T()` / constructor result, `self` in a
//! non-static method, a `HeapOwned`/`Borrow`-typed local or field — while
//! a genuinely nullable receiver (`Nullable(T)`, the usual `?.` case)
//! fails the predicate and keeps its `SafeField` guard untouched.
//!
//! # Why the result type is left as-is
//!
//! `obj?.field` is typed `Nullable(inner)` (the access yields `null` when
//! the receiver is null); `obj.field` is typed `inner`. The rewrite keeps
//! the node's `Nullable(inner)` type rather than peeling it: `SafeField`
//! only ever exists on a pointer-shaped field (codegen rejects a scalar
//! safe-read), so `inner` and `Nullable(inner)` share the same
//! `opaque_ptr` LLVM representation and the flat `field` load reads the
//! identical pointer. Keeping the wider `Nullable` type is the
//! conservative choice — downstream still treats the value as
//! possibly-null, a safe superset — and the only behavioural change is the
//! elided dead null branch. The subsequent `load_abi_attrs` analysis
//! (which runs after this post-check pass) re-stamps the narrowed `Field`
//! node's load attributes from its type.

use std::mem;

use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};
use axle_hir::{HirExpr, HirExprKind, HirProgram};

/// Rewrite every proven-safe `SafeField` into a `Field` across the
/// program's function and lambda bodies.
pub(crate) fn run(program: &mut HirProgram) {
    let mut pass = SafeFieldNarrow;
    pass.visit_program(program);
}

struct SafeFieldNarrow;

impl HirVisitMut for SafeFieldNarrow {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        // Descend first so a nested `a?.b?.c` narrows its inner accesses
        // before the outer one is examined; the outer receiver's static
        // type is unchanged by that, so a still-nullable outer receiver
        // correctly keeps its guard.
        walk_hir_expr_mut(self, expr);

        let receiver_nonnull = matches!(
            &expr.kind,
            HirExprKind::SafeField(f) if f.receiver.ty.is_nonnull_pointer()
        );
        if !receiver_nonnull {
            return;
        }
        // Move the field payload out of `SafeField` and re-wrap it as
        // `Field`; the placeholder is overwritten in the same breath, so
        // it never reaches a consumer. Everything else (receiver, index,
        // origin, load_attrs, and `expr.ty`) is preserved verbatim.
        if let HirExprKind::SafeField(f) = mem::replace(&mut expr.kind, HirExprKind::NullLiteral) {
            expr.kind = HirExprKind::Field(f);
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{
        AccessBytes, HirExpr, HirExprKind, HirFieldExpr, HirFunction, HirNodeId, HirProgram,
        HirType, TypeId,
    };

    use super::*;

    /// Build a `SafeField` access whose receiver carries `receiver_ty`.
    /// The access itself is typed `Nullable(inner)`, matching what sema
    /// stamps for `obj?.field`.
    fn safe_field_with_receiver(receiver_ty: HirType, inner: HirType) -> HirExpr {
        let receiver = HirExpr::new(
            HirNodeId::new(1),
            Span::dummy(),
            receiver_ty,
            HirExprKind::SelfExpr,
        );
        HirExpr::new(
            HirNodeId::new(2),
            Span::dummy(),
            HirType::Nullable(Box::new(inner)),
            HirExprKind::SafeField(HirFieldExpr {
                receiver: Box::new(receiver),
                index: 0,
                origin: TypeId::new(0),
                load_attrs: Default::default(),
                bytes: AccessBytes::default(),
            }),
        )
    }

    /// Run the pass over a single-function program whose body result is
    /// `expr`, and return the resulting expression kind.
    fn narrow_result(expr: HirExpr) -> HirExprKind {
        let mut program = HirProgram::new();
        let mut f = HirFunction::default();
        f.body.result = Some(Box::new(expr));
        program.push_function(f);
        run(&mut program);
        program.functions[0]
            .body
            .result
            .as_ref()
            .expect("body result present")
            .kind
            .clone()
    }

    #[test]
    fn test_safe_field_nonnull_receiver_narrows_to_field() {
        // A `HeapOwned<T>` receiver (the shape a `new T()` result / an
        // owned local carries) is proven non-null → the guard is dead.
        let expr = safe_field_with_receiver(
            HirType::HeapOwned(Box::new(HirType::User(TypeId::new(0)))),
            HirType::HeapOwned(Box::new(HirType::I32)),
        );
        assert!(
            matches!(narrow_result(expr), HirExprKind::Field(_)),
            "a non-null receiver must narrow `SafeField` to `Field`"
        );
    }

    #[test]
    fn test_safe_field_nonnull_receiver_preserves_result_type() {
        // Narrowing keeps the `Nullable(inner)` result type: the value is
        // still treated as possibly-null downstream (a safe superset), and
        // the field / Nullable share the same pointer representation.
        let expr = safe_field_with_receiver(
            HirType::Borrow(Box::new(HirType::User(TypeId::new(0)))),
            HirType::HeapShared(Box::new(HirType::I32)),
        );
        let mut program = HirProgram::new();
        let mut f = HirFunction::default();
        f.body.result = Some(Box::new(expr));
        program.push_function(f);
        run(&mut program);
        let result = program.functions[0]
            .body
            .result
            .as_ref()
            .expect("body result present");
        assert!(matches!(result.kind, HirExprKind::Field(_)));
        assert!(
            matches!(&result.ty, HirType::Nullable(_)),
            "the narrowed access keeps its Nullable result type"
        );
    }

    #[test]
    fn test_safe_field_nullable_receiver_stays_safe_field() {
        // The ordinary `?.` case: a `Nullable<T>` receiver can be null, so
        // the guard must survive. This is the miscompile boundary.
        let expr = safe_field_with_receiver(
            HirType::Nullable(Box::new(HirType::HeapOwned(Box::new(HirType::User(
                TypeId::new(0),
            ))))),
            HirType::HeapOwned(Box::new(HirType::I32)),
        );
        assert!(
            matches!(narrow_result(expr), HirExprKind::SafeField(_)),
            "a nullable receiver must keep its null guard"
        );
    }

    #[test]
    fn test_safe_field_primitive_receiver_stays_safe_field() {
        // A non-pointer receiver type is never proven non-null.
        let expr =
            safe_field_with_receiver(HirType::I64, HirType::HeapOwned(Box::new(HirType::I32)));
        assert!(
            matches!(narrow_result(expr), HirExprKind::SafeField(_)),
            "a non-pointer receiver must keep its null guard"
        );
    }
}
