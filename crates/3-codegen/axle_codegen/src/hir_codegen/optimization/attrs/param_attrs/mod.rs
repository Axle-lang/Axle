//! Per-parameter LLVM attribute derivers, split by the evidence they read:
//!
//!   - [`annotated`] — `noalias`, from `abi_attrs.noalias` (the source
//!                     `@noalias` OR-ed with the structural lone-`own`-pointer
//!                     rule decided in `axle_sema_passes::hir_analyses::param_abi_attrs`).
//!   - [`nullness`]  — `nonnull` / `noundef`, from `abi_attrs.nonnull` /
//!                     `.noundef`.
//!   - [`ref_attrs`] — `readonly` / `writeonly` / `nocapture`, from sema's
//!                     `param_ref_attrs` writes-through + escape proof.
//!   - [`dereferenceable`] — `dereferenceable(n)` / `align(n)`, from the same
//!                     non-null stamp plus the pointee's class layout.
//!   - [`value_window`] — `range(iN lo, hi)`, from sema's `window_claims` stamp on
//!                     a bounded integer parameter and the width of its slot.
//!
//! Each answers for **one slot** with data: no LLVM context, no attachment.
//! [`contribute`] is the single walk that asks LLVM what shape a slot is and
//! files every answer into the plan, so a parameter's whole attribute set is
//! one entry a test can compare instead of a result readable only from printed
//! IR.

pub mod annotated;
pub mod dereferenceable;
pub mod nullness;
pub mod ref_attrs;

use axle_hir::HirParameter;

use axle_codegen_llvm_kernel::annotate::{AttrKind, FnAttrPlan, ProvenAlignment, ValueRange};
use axle_codegen_llvm_kernel::calls;
use axle_codegen_llvm_kernel::ir::Function;

use crate::error::CodegenError;
use crate::hir_codegen::ctx::ProgramCodegen;
use crate::hir_codegen::optimization::attrs::pointee::PointeeLayout;
use crate::hir_codegen::optimization::attrs::value_window::{self, WindowClaim};
use crate::hir_codegen::read;

/// Whether a parameter lowered to a pointer slot. Most of these attributes are
/// pointer-only (LLVM rejects `nonnull` on an integer), so the answer gates
/// them; a named pair rather than a `bool` for four call sites.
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
/// attributes index by LLVM slot and the self-ABI decides how many leading
/// parameters the signature strips, so the raw list would attach each
/// parameter's attributes to the next slot.
///
/// # Errors
/// [`CodegenError`] when a parameter has no LLVM slot, which reports a broken
/// declaration (the two lists are built from each other).
pub(in crate::hir_codegen) fn contribute<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    plan: &mut FnAttrPlan,
    llvm_fn: Function<'ctx>,
    params: &[HirParameter],
    windows: WindowClaim,
) -> Result<(), CodegenError> {
    for (i, p) in params.iter().enumerate() {
        let shape = slot_shape(llvm_fn, i)?;
        let claims = SlotClaims {
            attrs: attrs_for(p, shape),
            pointee: dereferenceable::promised_layout(cg, p, shape),
            range: value_window::entry_range(
                read::parameter::entry_window(p),
                windows,
                slot_int_bits(llvm_fn, i)?,
            ),
        };
        file(plan, i as u32, claims);
    }
    Ok(())
}

/// What one parameter slot earns, gathered before it is filed.
struct SlotClaims {
    /// The zero-payload attributes.
    attrs: Vec<AttrKind>,
    /// The pointee's layout, for `dereferenceable(n)` and `align(n)`.
    pointee: Option<PointeeLayout>,
    /// The `range` of a bounded integer.
    range: Option<ValueRange>,
}

/// What LLVM lowered parameter `index` to: the one thing here read off the
/// emitted function and not sema's stamps.
fn slot_shape(llvm_fn: Function<'_>, index: usize) -> Result<SlotShape, CodegenError> {
    Ok(
        match calls::nth_param(llvm_fn, index)?.repr().as_pointer() {
            Some(_) => SlotShape::Pointer,
            None => SlotShape::Other,
        },
    )
}

/// The width of the integer LLVM lowered parameter `index` to, `None` for a slot
/// that is not an integer: the other half of what `range` needs.
fn slot_int_bits(llvm_fn: Function<'_>, index: usize) -> Result<Option<u32>, CodegenError> {
    Ok(calls::nth_param(llvm_fn, index)?
        .repr()
        .as_int()
        .map(|int| int.bits()))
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
fn file(plan: &mut FnAttrPlan, slot: u32, claims: SlotClaims) {
    let SlotClaims {
        attrs,
        pointee,
        range,
    } = claims;
    if attrs.is_empty() && pointee.is_none() && range.is_none() {
        return;
    }

    let entry = plan.param(slot);
    entry.attrs.extend(attrs);
    entry.range = range;

    if let Some(l) = pointee {
        entry.dereferenceable = Some(l.size);
        // The proof is minted here, where the layout's alignment enters the
        // plan; `0` and `1` are the trivial ABI default LLVM already assumes.
        entry.align = ProvenAlignment::from_abi_alignment(l.align);
    }
}
