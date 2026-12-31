//! Array-element storage widening at the memory boundary.
//!
//! A slot may hold its element under a wider type than the element has as a value.
//! [`ElementStorage`] is the one place that says which, and three readers match on it, so a
//! second widened element does not compile until each handles it:
//!
//! - [`super::table::HirTypeMapper::array_elem_storage_type`], the type of the slot;
//! - [`narrow_to_hir`], after a load;
//! - [`widen_to_storage`], before a store.

use axle_common::IntBits;
use axle_hir_core::ty::HirType;

use axle_hir::expr::HirLValue;

use axle_codegen_llvm_kernel::downcast;
use axle_codegen_llvm_kernel::ir::{Int, Value};

use crate::error::CodegenError;
use crate::labels;
use crate::ProgramCodegen;

/// How an array slot holds an element.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ElementStorage {
    /// Under the type the element has as a value.
    AsValue,
    /// A `bool`, one byte wide: the loop vectoriser emits `<N x i8>` stores and
    /// `memset`s, where the `<N x i1>` shape is valid IR it bails on. As a value it
    /// stays an `i1`, the shape a branch or a select tests.
    ByteWideBool,
}

impl ElementStorage {
    pub(crate) fn of(elem: &HirType) -> Self {
        match elem.is_bool() {
            true => Self::ByteWideBool,
            false => Self::AsValue,
        }
    }
}

/// `true` when the lvalue points at an array slot — the only case
/// where storage may be wider than the HIR element type. Other lvalue
/// shapes (locals, fields, derefs) follow the natural HIR mapping
/// because the alloca / GEP was emitted with that exact type.
///
/// Co-located with the [`narrow_to_hir`] / [`widen_to_storage`] pair
/// so all "is this an array-element write?" decisions live next to
/// the widening helpers they gate. Callers
/// (`assignment::assign`, `assignment::compound`,
/// `assignment::inc_dec`) ask this before invoking
/// [`widen_to_storage`].
pub(crate) fn is_array_element_target(lv: &HirLValue) -> bool {
    matches!(lv, HirLValue::Index { .. })
}

/// Convert a value loaded from an array slot back to its HIR shape.
/// A `trunc i8 → i1` for `Bool`; pass-through otherwise.
pub(crate) fn narrow_to_hir<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    v: Value<'ctx>,
    target: &HirType,
) -> Result<Value<'ctx>, CodegenError> {
    match ElementStorage::of(target) {
        ElementStorage::AsValue => Ok(v),
        ElementStorage::ByteWideBool => narrow_bool(cg, v),
    }
}

/// The `i1` a byte-wide `bool` slot was read as; a value forwarded from a store may
/// already be one.
fn narrow_bool<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    v: Value<'ctx>,
) -> Result<Value<'ctx>, CodegenError> {
    let i = downcast::expect_int(v, "array bool slot loads as an integer to narrow")?;
    if i.bits() == 1 {
        return Ok(v);
    }
    let i1_ty = cg.ir().bool_type();
    Ok(cg.ir().int_truncate(i, i1_ty, labels::LL_TRUNC)?.into())
}

/// Reverse of [`narrow_to_hir`]: widen an SSA value to the array's
/// storage shape before a `store`. `Bool` widens i1 → i8 via `zext`;
/// other types pass through.
pub(crate) fn widen_to_storage<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    v: Value<'ctx>,
    elem_ty: &HirType,
) -> Result<Value<'ctx>, CodegenError> {
    match ElementStorage::of(elem_ty) {
        ElementStorage::AsValue => Ok(v),
        ElementStorage::ByteWideBool => widen_bool(cg, v),
    }
}

/// The byte a `bool` slot stores for `v`: the one `v` was read from when there is one
/// ([`byte_wide_source`]).
fn widen_bool<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    v: Value<'ctx>,
) -> Result<Value<'ctx>, CodegenError> {
    let i = downcast::expect_int(v, "array bool value is an integer to widen")?;
    let storage = cg.ir().int_type(IntBits::B8);
    if i.repr() == storage {
        return Ok(v);
    }
    if let Some(src) = byte_wide_source(i) {
        return Ok(src.into());
    }
    Ok(cg.ir().int_z_extend(i, storage, labels::LL_ZEXT)?.into())
}

/// The byte `v` was truncated from, when [`narrow_to_hir`] produced it out of
/// another array slot — the `arr_a[i] = arr_b[j]` bool copy. Handing that byte
/// back skips a `zext` to the width it already had, and drops the `trunc` once
/// nothing else reads it.
fn byte_wide_source(v: Int<'_>) -> Option<Int<'_>> {
    if v.bits() != 1 {
        return None;
    }
    v.defining_truncation()
        .filter(|src| src.bits() == IntBits::B8.bits())
}

#[cfg(test)]
#[path = "array_storage_tests.rs"]
mod tests;
