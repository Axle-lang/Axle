//! Reading a struct through the address that names it.
//!
//! Pipeline role: called at every boundary where a lowered value meets a
//! declared slot — a call argument, an enum payload, an annotated `let`, a
//! store, a `return`, a struct literal's field. Entry: the value, already
//! accepted or about to be checked against the slot's type. Exit: a value whose
//! shape is the slot's.
//!
//! A struct method takes `self` as the **address** of its receiver's storage
//! (`HeapOwned<User(S)>`), which is what lets a `mut self` method write through
//! to the caller. Assignability lets that address stand where `S` itself is
//! declared, because for a class the two are one representation: a class value
//! *is* its object's address. For a struct they are not. The slot holds the
//! fields, so `self.dot(self)` passes an address where the callee reads a
//! struct, and nothing between sema and the backend reconciles the two.
//!
//! So the address is read through here, once, where the two types meet.

use std::mem;

use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::HirTypeDef;

use crate::hir_builder::ctx::LowerCtx;

/// Replace `value` by a read through it when it is the address of a struct and
/// `declared` is that struct. Every other pairing is left as it stands.
pub(crate) fn read_through_address(ctx: &mut LowerCtx, value: &mut HirExpr, declared: &HirType) {
    if !names_the_struct_declared(ctx, &value.ty, declared) {
        return;
    }
    let placeholder = HirExpr::error(value.id, value.span, value.ty.clone());
    let address = mem::replace(value, placeholder);
    let span = address.span;
    *value = ctx.make_expr(
        span,
        declared.clone(),
        HirExprKind::Deref(Box::new(address)),
    );
}

/// `true` when `found` is the address of the struct `declared` names.
fn names_the_struct_declared(ctx: &LowerCtx, found: &HirType, declared: &HirType) -> bool {
    let HirType::User(id) = declared else {
        return false;
    };
    let declared_is_a_struct = matches!(
        ctx.program.types.get(id.0 as usize),
        Some((_, HirTypeDef::Struct { .. }))
    );
    declared_is_a_struct && matches!(found, HirType::HeapOwned(pointee) if **pointee == *declared)
}
