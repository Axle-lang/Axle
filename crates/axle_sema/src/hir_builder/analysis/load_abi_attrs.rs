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

use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};
use axle_hir::{HirExpr, HirExprKind, HirProgram};

/// Walk every expression in the program and stamp `load_attrs` on
/// each `HirFieldExpr` / `SafeField(HirFieldExpr)` from the load's
/// resolved `HirExpr.ty`.
pub(in crate::hir_builder) fn run(program: &mut HirProgram) {
    let mut p = LoadAbiAttrsPass;
    p.visit_program(program);
}

struct LoadAbiAttrsPass;

impl HirVisitMut for LoadAbiAttrsPass {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        let nonnull = expr.ty.is_nonnull_pointer();
        match &mut expr.kind {
            HirExprKind::Field(f) | HirExprKind::SafeField(f) => {
                f.load_attrs.nonnull = nonnull;
            }
            _ => {}
        }
        walk_hir_expr_mut(self, expr);
    }
}
