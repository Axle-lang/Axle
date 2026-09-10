//! Per-parameter LLVM attribute derivers, split by the evidence they read:
//!
//!   - [`annotated`] — `noalias`, from `abi_attrs.noalias` (the source
//!                     `@noalias` OR-ed with the structural lone-`own`-pointer
//!                     rule decided in `axle_sema::hir_analyses::param_abi_attrs`).
//!   - [`nullness`]  — `nonnull` / `noundef`, from `abi_attrs.nonnull` /
//!                     `.noundef`.
//!   - [`ref_attrs`] — `readonly` / `writeonly` / `nocapture`, from sema's
//!                     `param_ref_attrs` writes-through + escape proof.
//!   - [`dereferenceable`] — `dereferenceable(n)` / `align(n)`, from the same
//!                     non-null stamp plus the pointee's class layout.
//!
//! Each answers for **one slot** and answers with data: no LLVM context, no
//! attachment, nothing to sequence. [`contribute`] is the single walk that
//! asks LLVM what shape a slot is and files every answer into the plan, so a
//! parameter's whole attribute set is one entry a test can compare — instead
//! of four passes each re-walking the list and re-asking the same question,
//! whose combined result could only be read back out of printed IR.

pub mod annotated;
pub mod dereferenceable;
pub mod nullness;
pub mod ref_attrs;

use inkwell::types::BasicTypeEnum;
use inkwell::values::FunctionValue;

use axle_codegen_kernel::annotate::{AttrKind, FnAttrPlan};
use axle_codegen_kernel::calls;
use axle_hir::HirParameter;

use crate::error::CodegenError;
use crate::hir_codegen::ctx::ProgramCodegen;
use crate::hir_codegen::optimization::attrs::pointee::PointeeLayout;

/// Whether a parameter lowered to a pointer slot.
///
/// Most of these attributes are pointer-only — LLVM rejects `nonnull` on an
/// integer — so the answer gates them. A named pair rather than a `bool`,
/// because it crosses four call sites (CONV-015).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::hir_codegen) enum SlotShape {
    /// The slot holds a pointer.
    Pointer,
    /// The slot holds anything else.
    Other,
}

/// File every parameter-position attribute into `plan`.
///
/// `params` must be `read::function::abi_params`' slice, not `f.params`:
/// attributes index by LLVM slot, and how many leading parameters the
/// signature strips is the self-ABI's answer, not a fixed one. Passing the
/// raw list would attach each parameter's attributes onto the next slot.
///
/// # Errors
/// [`CodegenError`] when a parameter has no matching LLVM slot — the two
/// lists are built from each other, so it reports a broken declaration
/// rather than a shape the caller can meet.
pub(in crate::hir_codegen) fn contribute<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    plan: &mut FnAttrPlan,
    llvm_fn: FunctionValue<'ctx>,
    params: &[HirParameter],
) -> Result<(), CodegenError> {
    for (i, p) in params.iter().enumerate() {
        let shape = slot_shape(llvm_fn, i)?;
        file(
            plan,
            i as u32,
            attrs_for(p, shape),
            dereferenceable::promised_layout(cg, p, shape),
        );
    }
    Ok(())
}

/// What LLVM lowered parameter `index` to — the only thing here read off the
/// emitted function rather than off sema's stamps, and read once per slot.
fn slot_shape(llvm_fn: FunctionValue<'_>, index: usize) -> Result<SlotShape, CodegenError> {
    Ok(match calls::nth_param(llvm_fn, index)?.get_type() {
        BasicTypeEnum::PointerType(_) => SlotShape::Pointer,
        _ => SlotShape::Other,
    })
}

/// The three zero-payload derivations, in one list for one slot.
fn attrs_for(p: &HirParameter, shape: SlotShape) -> Vec<AttrKind> {
    nullness::attrs(p, shape)
        .into_iter()
        .chain(annotated::attrs(p, shape))
        .chain(ref_attrs::attrs(p, shape))
        .collect()
}

/// Write one slot's answers into the plan, creating its entry only when
/// there is something to say — a slot that earns nothing must leave no
/// entry behind, or an equality assertion on the plan reads a difference
/// where there is none.
fn file(plan: &mut FnAttrPlan, slot: u32, attrs: Vec<AttrKind>, pointee: Option<PointeeLayout>) {
    if attrs.is_empty() && pointee.is_none() {
        return;
    }

    let entry = plan.param(slot);
    entry.attrs.extend(attrs);

    if let Some(l) = pointee {
        entry.dereferenceable = Some(l.size);
        // 0 and 1 are the trivial ABI default LLVM already assumes.
        entry.align = (l.align > 1).then_some(l.align);
    }
}
