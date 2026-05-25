//! Stamp `HirFieldExpr.load_attrs` for every field access in the
//! program.
//!
//! The rule mirrors the parameter-side `analysis::param_abi_attrs`:
//! a field load whose materialised value is one of the owning /
//! borrowing pointer wrappers (`HeapOwned<T>` / `HeapShared<T>` /
//! `Borrow<T>` / `ArenaRef<T>`) is guaranteed non-null by Axle's
//! ownership system. Codegen reads `field.load_attrs.nonnull` and
//! attaches the `!nonnull` metadata to the LLVM load instruction
//! ; the predicate itself lives on [`HirType::is_nonnull_pointer`],
//! shared with the param side.
//!
//! `noundef` and `dereferenceable` slots on `LoadAbiAttrs` stay
//! defaulted-false until the load site carries the pointee-size
//! data those attributes need.
//!
//! # `SafeField` peeling
//!
//! For `obj?.field` (`HirExprKind::SafeField`), `expr.ty` is
//! `Nullable(inner)` because the access produces a Nullable result
//! (`null` if the receiver was null). The LLVM load that codegen
//! emits inside the load branch lives **before** the wrap into
//! Nullable — at that point the value IS non-null (the receiver
//! was non-null AND the field is HeapOwned/HeapShared/Borrow).
//! The stamp must peel the Nullable wrapper before testing so the
//! `!nonnull` metadata attaches as it did pre-stamp.

use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};
use axle_hir::{HirExpr, HirExprKind, HirProgram, HirType};

/// Walk every expression in the program and stamp `load_attrs` on
/// each `HirFieldExpr` / `SafeField(HirFieldExpr)` from the load's
/// resolved `HirExpr.ty` (peeled through `Nullable` for SafeField).
pub(in crate::hir_builder) fn run(program: &mut HirProgram) {
    let mut p = LoadAbiAttrsPass;
    p.visit_program(program);
}

struct LoadAbiAttrsPass;

impl HirVisitMut for LoadAbiAttrsPass {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        // Compute the predicate against the load's effective type
        // before borrowing `expr.kind` mutably. For SafeField the
        // effective type is the inner type of the Nullable wrapper.
        let nonnull = match &expr.kind {
            HirExprKind::Field(_) => expr.ty.is_nonnull_pointer(),
            HirExprKind::SafeField(_) => match &expr.ty {
                HirType::Nullable(inner) => inner.is_nonnull_pointer(),
                other => other.is_nonnull_pointer(),
            },
            _ => false,
        };
        match &mut expr.kind {
            HirExprKind::Field(f) | HirExprKind::SafeField(f) => {
                f.load_attrs.nonnull = nonnull;
            }
            _ => {}
        }
        walk_hir_expr_mut(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{
        HirExpr, HirExprKind, HirFieldExpr, HirFunction, HirNodeId, HirProgram, HirType, TypeId,
    };

    fn field_expr(ty: HirType, kind_ctor: fn(HirFieldExpr) -> HirExprKind) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            ty,
            kind_ctor(HirFieldExpr {
                receiver: Box::new(HirExpr::new(
                    HirNodeId::new(1),
                    Span::dummy(),
                    HirType::User(TypeId::new(0)),
                    HirExprKind::IntLiteral(0),
                )),
                index: 0,
                origin: TypeId::new(0),
                load_attrs: Default::default(),
            }),
        )
    }

    fn run_on(expr: HirExpr) -> bool {
        let mut p = HirProgram::new();
        let mut f = HirFunction::default();
        f.body.result = Some(Box::new(expr));
        p.push_function(f);
        run(&mut p);
        let result = p.functions[0].body.result.as_ref().unwrap();
        match &result.kind {
            HirExprKind::Field(f) | HirExprKind::SafeField(f) => f.load_attrs.nonnull,
            _ => panic!("unexpected expr kind"),
        }
    }

    #[test]
    fn field_of_heap_owned_pointer_is_nonnull() {
        let ty = HirType::HeapOwned(Box::new(HirType::I32));
        assert!(run_on(field_expr(ty, HirExprKind::Field)));
    }

    #[test]
    fn field_of_primitive_is_not_nonnull() {
        assert!(!run_on(field_expr(HirType::I32, HirExprKind::Field)));
    }

    #[test]
    fn field_of_nullable_is_not_nonnull() {
        let ty = HirType::Nullable(Box::new(HirType::HeapOwned(Box::new(HirType::I32))));
        assert!(!run_on(field_expr(ty, HirExprKind::Field)));
    }

    /// Regression: `obj?.field` peels `Nullable<HeapOwned<T>>` before
    /// testing — the LLVM load that codegen emits inside the
    /// receiver-non-null branch loads a non-null pointer.
    #[test]
    fn safe_field_peels_nullable_then_tests() {
        let ty = HirType::Nullable(Box::new(HirType::HeapOwned(Box::new(HirType::I32))));
        assert!(run_on(field_expr(ty, HirExprKind::SafeField)));
    }

    #[test]
    fn safe_field_of_non_pointer_inner_is_not_nonnull() {
        let ty = HirType::Nullable(Box::new(HirType::I32));
        assert!(!run_on(field_expr(ty, HirExprKind::SafeField)));
    }
}
