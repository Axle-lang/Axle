//! Array-element storage widening at the memory boundary.
//!
//! Some HIR scalar types are stored in arrays under a wider LLVM
//! type than they use as SSA values. The only case today is `Bool`:
//! stored as `i8` (so LLVM's loop vectoriser emits `<N x i8>` stores
//! / `memcpy` / `memset` cleanly), used as `i1` in SSA so branches
//! and selects keep their predicate shape. The mapping itself lives
//! on [`super::table::HirTypeMapper::array_elem_storage_type`].
//!
//! [`narrow_to_hir`] runs after a load (`storage → SSA`); [`widen_to_storage`]
//! runs before a store (`SSA → storage`). Both are no-ops when the
//! HIR type and its storage type already match.

use axle_common::IntBits;
use axle_hir::{HirLValue, HirType};

use axle_codegen_llvm_kernel::downcast;
use axle_codegen_llvm_kernel::ir::{Int, Value};

use crate::error::CodegenError;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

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
pub(in crate::hir_codegen) fn is_array_element_target(lv: &HirLValue) -> bool {
    matches!(lv, HirLValue::Index { .. })
}

/// Convert a value loaded from an array slot back to its HIR shape.
/// Currently a `trunc i8 → i1` for `Bool`; pass-through otherwise.
pub(in crate::hir_codegen) fn narrow_to_hir<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    v: Value<'ctx>,
    target: &HirType,
) -> Result<Value<'ctx>, CodegenError> {
    if !matches!(target, HirType::Bool) {
        return Ok(v);
    }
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
///
/// The peephole is [`byte_wide_source`].
pub(in crate::hir_codegen) fn widen_to_storage<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    v: Value<'ctx>,
    elem_ty: &HirType,
) -> Result<Value<'ctx>, CodegenError> {
    if !matches!(elem_ty, HirType::Bool) {
        return Ok(v);
    }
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
