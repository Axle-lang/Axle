//! Resolve a `HirLValue` to its backing LLVM pointer.
//!
//! Shared by every write path in the assignment family (`assign`,
//! `compound`, `inc_dec`, `addr_of`) and by the read-side index
//! reuse: `assign`'s `Index` lvalue funnels through the same
//! `compute_index_gep` the read path uses, so a future change to
//! the GEP shape can't drift between read and write.
//!
//! The two projection resolvers are also reachable on their own
//! ([`field_place_ptr`], [`index_place_ptr`]) because `&<place>`
//! addresses the very same storage a write to that place would reach.
//! An `&arr[i]` that computed its own address — or worse, spilled the
//! element's *value* into a temporary — would hand out a pointer the
//! write path never agrees with.

use axle_codegen_kernel::downcast;
use axle_codegen_kernel::ir::Addr;
use axle_hir::TypeId;
use axle_hir::{HirExpr, HirLValue};

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ctx::resolve::ctx_hint;
use crate::hir_codegen::{mem, ProgramCodegen};
use crate::labels;

/// Resolve a `HirLValue` to the address it writes through, carrying the type
/// that address holds.
///
/// Every arm answers the type from its own authority rather than from a second
/// opinion handed in beside it: a field and an element take it from the layout
/// the GEP was computed through, a binding from the HIR type its alloca was
/// created at (`stmt::var_decl`), a deref from the pointer's own payload. A
/// store through the result is then measured against what is really there —
/// which an LLVM pointer, carrying no pointee type, cannot say by itself.
///
/// `Local` / `Param` go through `LocalSlot::as_alloca` /
/// `ParamSlot::as_alloca`, which fail loudly if the slot is
/// `Direct` — sema's `param_analysis` and `for_of_range` should
/// route mutable / address-taken bindings through `Alloca` so a
/// write site here is unreachable on `Direct`.
pub(in crate::hir_codegen) fn lvalue_ptr<'ctx, 'hir>(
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
        } => field_place_ptr(cg, receiver, *index, origin.0),
        HirLValue::Index {
            receiver,
            idx,
            idx_signedness,
            check,
            len_source,
        } => index_place_ptr(
            cg,
            mem::IndexAccess {
                receiver,
                idx,
                idx_signedness: *idx_signedness,
                check: *check,
                len_source: *len_source,
            },
        ),
        HirLValue::Error => Err(internal_err(msg::HIR_LVALUE_ERROR_REACHED_CODEGEN)),
    }
}

/// GEP that addresses `receiver.field_{index}` as a writable
/// pointer. Mirrors the read-side pattern in `crate::hir_codegen::mem::field`
/// but stops at the GEP — the caller stores into the returned
/// pointer.
///
/// The receiver is resolved to the pointer addressing its *backing
/// storage* via [`crate::hir_codegen::mem::place_base_ptr`],
/// so the store lands on the real slot: a by-value `struct`
/// local/param resolves to its own alloca — `p.x = …` mutates `p` in
/// place (value-type field semantics) — and a heap-pointer receiver (a
/// `HeapOwned` class instance, `self`, …) writes through the object
/// pointer. Sema rejects field writes on by-value temporaries upstream
/// (`cannot_mutate_temporary_field`), so the resolver only ever sees a
/// receiver with real storage here.
pub(super) fn field_place_ptr<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    receiver: &HirExpr,
    index: u32,
    origin: u32,
) -> Result<Addr<'ctx>, CodegenError> {
    let origin_ty = TypeId::new(origin);
    let st = cg.resolve_struct_type(origin_ty)?;
    let recv_ptr = mem::place_base_ptr(cg, receiver, labels::LL_LV_RECV_TMP)?;
    // Shift past the class `__type_id` header (no-op for structs), then
    // route through the shared `cached_struct_field_gep` so a read of
    // `obj.x` followed by `obj.x = …` (or vice versa) inside the same
    // block shares the GEP — the cache is keyed on `(recv_ptr,
    // field_index, struct_ty)` only, ignoring the cosmetic label.
    let index = cg.phys_field_index(origin_ty, index);
    mem::cached_struct_field_gep(cg, st, recv_ptr, index, &labels::ll_field_lvalue_gep(index))
}

/// The address a local's slot is — the slot's own record of it.
///
/// The type is not recomputed here. `stmt::var_decl` created the alloca at a
/// type and the slot kept it, so the write addresses exactly what was made.
/// Asking a second source is what put a `[8 x i32]` in front of a pointer
/// slot: `let a : i32[] = i32[8](0)` allocas at the declared dynamic type
/// while `HirLocal::ty` answers the static one.
fn local_place_addr<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    id: axle_hir::LocalId,
) -> Result<Addr<'ctx>, CodegenError> {
    cg.resolve_local(id, ctx_hint::LVALUE)?.as_alloca()
}

/// The address a parameter's slot is — [`local_place_addr`] for the other
/// binding kind, and for the same reason.
fn param_place_addr<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    id: axle_hir::ParamId,
) -> Result<Addr<'ctx>, CodegenError> {
    cg.resolve_param(id, ctx_hint::LVALUE)?.as_alloca()
}

/// The address `*p = …` writes through: the pointer's own value, holding what
/// the pointer's type says it points at.
///
/// Sema's `deref_non_pointer` gate guarantees the operand is a pointer; a
/// non-pointer reaching here is a sema↔codegen drift, surfaced as a typed error
/// rather than an `into_pointer_value()` panic. The payload type is asked of
/// the same operand, so a pointer with no payload is that same drift and not a
/// width to guess at.
fn deref_place_addr<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    expr: &HirExpr,
) -> Result<Addr<'ctx>, CodegenError> {
    let v = cg.lower_expr(expr)?;
    if !v.is_pointer_value() {
        return Err(internal_err(msg::DEREF_LVALUE_OPERAND_NOT_POINTER));
    }
    let ptr = downcast::expect_ptr(v, "deref lvalue operand is a pointer")?;
    let pointee = expr
        .ty
        .peel_pointer()
        .ok_or_else(|| internal_err(msg::DEREF_LVALUE_OPERAND_NOT_POINTER))?;
    Ok(Addr::assume(ptr, cg.mcg.type_mapper.map(pointee)?))
}

/// GEP for `receiver[idx] = …` (and for `&receiver[idx]`, which
/// addresses the same element). Delegates to
/// [`crate::hir_codegen::mem::compute_index_gep`] so read, write and
/// address-of paths stay in lockstep — including the guard policy and
/// the length source sema stamped on the access.
pub(super) fn index_place_ptr<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    access: mem::IndexAccess<'_>,
) -> Result<Addr<'ctx>, CodegenError> {
    let plan = mem::GepPlan::place(labels::LL_LV_ARR_TMP, labels::LL_LV_IDX);
    mem::compute_index_gep(cg, access, plan)
}
