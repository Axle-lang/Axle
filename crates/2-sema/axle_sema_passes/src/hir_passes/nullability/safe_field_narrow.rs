//! `obj?.field` → `obj.field` narrowing on a proven-non-null receiver.
//!
//! A post-check HIR simplifier (a sibling of `peephole` / `strength_reduce`):
//! it rewrites [`HirExprKind::SafeField`] into [`HirExprKind::Field`] — same
//! receiver, field index, origin, load attributes and result type — for every
//! access whose receiver is statically non-null, so codegen takes the flat
//! `field` path instead of an alloca + zero-init + three blocks + null-check
//! branch + reload.
//!
//! The proof is the miscompile boundary: narrowing a receiver that *can* be
//! null turns a runtime guard into a null dereference, not a diagnostic.
//!
//! It fires only on
//! [`HirType::is_nonnull_pointer`](axle_hir_core::ty::HirType::is_nonnull_pointer), the
//! single trusted non-null fact the backend already relies on for the
//! `!nonnull` load metadata `load_abi_attrs` stamps, so `HeapOwned` /
//! `HeapShared` / `HeapWeak` / `Borrow` / `ArenaRef` receivers qualify (a `new
//! T()`, `self` in a non-static method) while a genuinely `Nullable(T)`
//! receiver fails and keeps its guard.
//!
//! The node keeps its `Nullable(inner)` type rather than peeling to `inner`:
//! `SafeField` only exists on a pointer-shaped field, so the two share the same
//! `opaque_ptr` LLVM representation and the flat load reads the identical pointer.
//! The wider type is the conservative choice — downstream still treats the value
//! as possibly-null, a safe superset — and the only behavioural change is the
//! elided dead branch. `load_abi_attrs` (which runs after this pass) re-stamps the
//! narrowed node's load attributes.
//!
//! The descent is bottom-up (`walk_hir_expr_mut` first), so `a?.b?.c` narrows its
//! inner access before the outer one is examined and a still-nullable outer
//! receiver correctly keeps its guard.

use std::mem;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::HirProgram;
use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};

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
    use axle_hir_core::ids::{HirNodeId, LambdaId, TypeId};
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::AccessBytes;

    use axle_hir::expr::{HirExpr, HirExprKind, HirFieldExpr};
    use axle_hir::program::{HirFunction, HirLambda, HirProgram};
    use axle_hir::stmt::HirBlock;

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
                receiver_storage: Default::default(),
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

    /// `n?.inner?.value`, where the inner access is over a non-null receiver:
    /// the inner guard is dead and goes, while the outer receiver is still
    /// nullable and keeps its guard.
    #[test]
    fn test_safe_field_nested_inner_narrows_and_outer_keeps_its_guard() {
        let inner = safe_field_with_receiver(
            HirType::HeapOwned(Box::new(HirType::User(TypeId::new(0)))),
            HirType::HeapOwned(Box::new(HirType::I32)),
        );
        let outer = HirExpr::new(
            HirNodeId::new(3),
            Span::dummy(),
            HirType::Nullable(Box::new(HirType::I32)),
            HirExprKind::SafeField(HirFieldExpr {
                receiver: Box::new(inner),
                index: 0,
                origin: TypeId::new(0),
                load_attrs: Default::default(),
                bytes: AccessBytes::default(),
                receiver_storage: Default::default(),
            }),
        );
        let HirExprKind::SafeField(outer_field) = narrow_result(outer) else {
            panic!("a nullable receiver keeps the outer guard");
        };
        assert!(
            matches!(outer_field.receiver.kind, HirExprKind::Field(_)),
            "the inner access over a non-null receiver is narrowed"
        );
    }

    /// A raw pointer may be null whatever it points at, so its `?.` keeps the
    /// guard: only the `HeapOwned`-family receivers are proven non-null.
    #[test]
    fn test_safe_field_raw_pointer_receiver_stays_safe_field() {
        let expr = safe_field_with_receiver(
            HirType::Ptr(None),
            HirType::HeapOwned(Box::new(HirType::I32)),
        );
        assert!(
            matches!(narrow_result(expr), HirExprKind::SafeField(_)),
            "a raw pointer may be null and keeps its guard"
        );
    }

    /// Lambda bodies are narrowed as well as function bodies: the pass visits
    /// `program.lambdas`, so a closure's non-null access loses its dead guard.
    #[test]
    fn test_safe_field_lambda_body_nonnull_receiver_narrows() {
        let access = safe_field_with_receiver(
            HirType::HeapOwned(Box::new(HirType::User(TypeId::new(0)))),
            HirType::HeapOwned(Box::new(HirType::I32)),
        );
        let mut program = HirProgram::new();
        program.lambdas.push(HirLambda {
            id: LambdaId::new(0),
            params: Vec::new(),
            return_type: HirType::Nullable(Box::new(HirType::I32)),
            body: HirBlock::with_result(Vec::new(), access, Span::dummy()),
            is_async: false,
            span: Span::dummy(),
        });
        run(&mut program);
        let result = program.lambdas[0]
            .body
            .result
            .as_ref()
            .expect("the lambda body keeps its result");
        assert!(
            matches!(result.kind, HirExprKind::Field(_)),
            "a non-null receiver in a lambda is narrowed"
        );
    }
}
