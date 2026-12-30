//! Resolve a `HirLValue` to its backing LLVM pointer.
//!
//! Shared by `assign`, `compound` and `inc_dec`. An `Index` lvalue funnels
//! through the same `compute_index_gep` the read path uses, so the GEP shape
//! cannot drift between read and write.
//!
//! The two projection resolvers are also reachable on their own
//! ([`field_place_ptr`], [`index_place_ptr`]) because `addr_of` takes `&<place>`
//! through them: an `&arr[i]` that computed its own address, or spilled the
//! element's *value* into a temporary, would hand out a pointer the write path
//! never agrees with.

use axle_hir_core::ids::TypeId;
use axle_hir_core::positions::FieldIndex;

use axle_hir::expr::{HirExpr, HirLValue};

use axle_codegen_llvm_kernel::ir::Addr;

use crate::ctx::resolve::ctx_hint;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use crate::{mem, ProgramCodegen};

/// The address a `HirLValue` writes through, carrying the type that address
/// holds.
///
/// Every arm answers the type from its own authority: a field and an element
/// from the layout the GEP was computed through, a binding from the type its
/// alloca was created at (`stmt::var_decl`), a deref from the pointer's own
/// payload. A store through the result is then measured against what is really
/// there, which an LLVM pointer carries no pointee type to say.
///
/// `Local` / `Param` go through `as_alloca`, which refuses a `Direct` slot:
/// sema's `slot_class` stamps `Alloca` on every binding a statement rebinds or a
/// site addresses, so a write site never reaches `Direct`.
pub(crate) fn lvalue_ptr<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    lv: &HirLValue,
) -> Result<Addr<'ctx>, CodegenError> {
    match lv {
        HirLValue::Local(id) => local_place_addr(cg, *id),
        HirLValue::Param(id) => param_place_addr(cg, *id),
        HirLValue::Deref(expr) => deref_place_addr(cg, expr),
        HirLValue::Field {
            receiver,
            index,
            origin,
            ..
        } => field_place_ptr(
            cg,
            receiver,
            FieldRef {
                index: *index,
                origin: *origin,
            },
        ),
        HirLValue::Index {
            receiver,
            idx,
            idx_signedness,
            check,
            len_source,
            ..
        } => index_place_ptr(
            cg,
            mem::IndexAccess {
                receiver,
                idx,
                idx_signedness: *idx_signedness,
                check: check.value,
                len_source: *len_source,
            },
        ),
        HirLValue::Error => Err(internal_err(msg::HIR_LVALUE_ERROR_REACHED_CODEGEN)),
    }
}

/// A field named by its logical position and the type that declares it.
#[derive(Clone, Copy)]
pub(crate) struct FieldRef {
    pub(crate) index: FieldIndex,
    pub(crate) origin: TypeId,
}

/// The writable address of `receiver.field_{index}`: the GEP the read side
/// (`mem::field`) builds, stopping before the load.
///
/// The receiver is resolved through [`mem::place_base_ptr`] to its *backing
/// storage*, so the store lands on the real slot: a by-value `struct` local or
/// param resolves to its own alloca (`p.x = …` mutates `p` in place), and a
/// heap-pointer receiver (a `HeapOwned` instance, `self`) writes through the
/// object pointer. Sema rejects field writes on by-value temporaries
/// (`cannot_mutate_temporary_field`), so the receiver always has real storage.
pub(super) fn field_place_ptr<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    receiver: &HirExpr,
    field: FieldRef,
) -> Result<Addr<'ctx>, CodegenError> {
    let st = cg.resolve_struct_type(field.origin)?;
    let recv_ptr = mem::place_base_ptr(
        cg,
        receiver,
        mem::GepLabels {
            spill: labels::LL_LV_RECV_TMP,
            index_gep: labels::LL_LV_IDX,
        },
    )?;
    let index = cg.phys_field_index(field.origin, field.index);
    mem::cached_struct_field_gep(cg, st, recv_ptr, index, &labels::ll_field_lvalue_gep(index))
}

/// The address of a local's slot, with the type the slot itself recorded.
///
/// The type is not recomputed from `HirLocal::ty`: `let a : i32[] = i32[8](0)`
/// allocas at the declared dynamic type while `HirLocal::ty` answers the static
/// one, so a second source would put a `[8 x i32]` in front of a pointer slot.
fn local_place_addr<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    id: axle_hir_core::ids::LocalId,
) -> Result<Addr<'ctx>, CodegenError> {
    cg.resolve_local(id, ctx_hint::LVALUE)?.as_alloca()
}

/// [`local_place_addr`] for a parameter, for the same reason.
fn param_place_addr<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    id: axle_hir_core::ids::ParamId,
) -> Result<Addr<'ctx>, CodegenError> {
    cg.resolve_param(id, ctx_hint::LVALUE)?.as_alloca()
}

/// The address `*p = …` writes through: the pointer's own value, holding what
/// the pointer's type says it points at.
///
/// Sema's `deref_non_pointer` gate guarantees a pointer operand; anything else
/// is sema↔codegen drift and a typed error. The payload type is asked of the
/// same operand, so a pointer with no payload is that drift too, not a width to
/// guess.
fn deref_place_addr<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    expr: &HirExpr,
) -> Result<Addr<'ctx>, CodegenError> {
    let ptr = cg
        .lower_expr(expr)?
        .as_pointer()
        .ok_or_else(|| internal_err(msg::DEREF_LVALUE_OPERAND_NOT_POINTER))?;
    let pointee = expr
        .ty
        .peel_pointer()
        .ok_or_else(|| internal_err(msg::DEREF_LVALUE_OPERAND_NOT_POINTER))?;
    Ok(Addr::assume(ptr, cg.mcg.type_mapper.map(pointee)?))
}

/// The GEP for `receiver[idx] = …` and for `&receiver[idx]`, which addresses the
/// same element. It delegates to [`mem::compute_index_gep`] so read, write and
/// address-of share the guard policy and the length source sema stamped on the
/// access.
pub(super) fn index_place_ptr<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    access: mem::IndexAccess<'_>,
) -> Result<Addr<'ctx>, CodegenError> {
    let plan = mem::GepPlan::place(labels::LL_LV_ARR_TMP, labels::LL_LV_IDX);
    mem::compute_index_gep(cg, access, plan)
}
