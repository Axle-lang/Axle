//! Array-element storage widening at the memory boundary.
//!
//! Some HIR scalar types are stored in arrays under a wider LLVM
//! type than they use as SSA values. The only case today is `Bool`:
//! stored as `i8` (so LLVM's loop vectoriser emits `<N x i8>` stores
//! / `memcpy` / `memset` cleanly), used as `i1` in SSA so branches
//! and selects keep their predicate shape. The mapping itself lives
//! on [`super::types::HirTypeMapper::array_elem_storage_type`].
//!
//! [`narrow_to_hir`] runs after a load (`storage → SSA`); [`widen_to_storage`]
//! runs before a store (`SSA → storage`). Both are no-ops when the
//! HIR type and its storage type already match.

use super::ProgramCodegen;
use crate::error::CodegenError;
use crate::labels;
use axle_hir::{HirLValue, HirType};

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
use crate::hir_codegen::ctx::llvm_helpers;
use axle_codegen_kernel::expect_int;
use inkwell::values::BasicValueEnum;

/// Convert a value loaded from an array slot back to its HIR shape.
/// Currently a `trunc i8 → i1` for `Bool`; pass-through otherwise.
pub(in crate::hir_codegen) fn narrow_to_hir<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    v: BasicValueEnum<'ctx>,
    target: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    if !matches!(target, HirType::Bool) {
        return Ok(v);
    }
    let i = expect_int(v, "array bool slot loads as an integer to narrow")?;
    if i.get_type().get_bit_width() == 1 {
        return Ok(v);
    }
    let i1_ty = cg.context.bool_type();
    Ok(cg
        .mcg
        .builder
        .build_int_truncate(i, i1_ty, labels::LL_TRUNC)?
        .into())
}

/// Reverse of [`narrow_to_hir`]: widen an SSA value to the array's
/// storage shape before a `store`. `Bool` widens i1 → i8 via `zext`;
/// other types pass through.
///
/// Peephole: when the input is itself the result of a
/// `trunc i8 → i1` (i.e. a value freshly narrowed by
/// [`narrow_to_hir`] from another i8 storage slot — typical for
/// `arr_a[i] = arr_b[j]` bool copies), return the trunc's
/// operand directly. Skips an emitted `zext i1 → i8` instruction
/// that LLVM-O0 would otherwise carry through to the binary, and
/// drops the dead trunc once nothing else uses it.
pub(in crate::hir_codegen) fn widen_to_storage<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    v: BasicValueEnum<'ctx>,
    elem_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    if !matches!(elem_ty, HirType::Bool) {
        return Ok(v);
    }
    let i = expect_int(v, "array bool value is an integer to widen")?;
    let i8_ty = cg.context.i8_type();
    if i.get_type() == i8_ty {
        return Ok(v);
    }
    if let Some(src) = trunc_from_i8_source(v) {
        return Ok(src);
    }
    Ok(cg
        .mcg
        .builder
        .build_int_z_extend(i, i8_ty, labels::LL_ZEXT)?
        .into())
}

/// If `v` is the result of a `trunc i8 → i1` instruction, return
/// the i8 operand of that trunc. `None` otherwise (constant, phi,
/// other compute, or wider source). Used to short-circuit
/// `zext i1 (trunc i8 X) → i8` back to `X`.
fn trunc_from_i8_source<'ctx>(v: BasicValueEnum<'ctx>) -> Option<BasicValueEnum<'ctx>> {
    let int_v = match v {
        BasicValueEnum::IntValue(iv) => iv,
        _ => return None,
    };
    if int_v.get_type().get_bit_width() != 1 {
        return None;
    }
    let instr = int_v.as_instruction()?;
    if instr.get_opcode() != inkwell::values::InstructionOpcode::Trunc {
        return None;
    }
    let operand = llvm_helpers::operand_value(instr.get_operand(0)?)?;
    let src_int = match operand {
        BasicValueEnum::IntValue(iv) if iv.get_type().get_bit_width() == 8 => iv,
        _ => return None,
    };
    Some(src_int.into())
}
