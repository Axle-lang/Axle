//! The screening of an [`FnAttrPlan`] against the function it is about to be
//! applied to.
//!
//! Entry: a plan and a declaration. Exit: `Ok` when every slot, operand and
//! attribute operand is one LLVM accepts, or the typed refusal naming the first
//! that is not. Nothing is attached here, so a refusal leaves the function
//! exactly as it was found.

use crate::attr_plan::{FnAttrPlan, ParamAttrPlan};
use crate::builder::Function;
use crate::ir::{IrError, IrResult};

/// A parameter slot in the plan does not exist on the function. LLVM
/// indexes parameter attributes positionally, so an out-of-range slot is
/// either an attribute silently lost or one landing on nothing — both are
/// caught here instead of at `verify()`.
const SLOT_PAST_ARITY: &str = "apply_fn_plan: a parameter slot is past the function's arity";

/// An `allocsize` operand names an argument the function does not have.
/// LLVM reads the allocation size *out of that argument*, so an index past
/// the arity is malformed IR — rejected by the verifier at the end of the
/// compilation, with nothing naming the row that produced it.
const ALLOCSIZE_SLOT_PAST_ARITY: &str =
    "apply_fn_plan: an allocsize operand names an argument past the function's arity";

/// An `allocsize` operand names a parameter that is not an integer.
const ALLOCSIZE_ARG_NOT_INT: &str = "allocsize operand is not an integer parameter";

/// Two parameter entries claim the same slot. Each would be applied in turn,
/// so the later one lands on top of the earlier — the merge
/// [`FnAttrPlan::param`] exists to prevent, reached around by a literal plan.
const DUPLICATE_SLOT: &str = "apply_fn_plan: two parameter entries claim the same slot";

/// A `range` names a slot that is not an integer of the range's width. LLVM's
/// verifier rejects the attribute on any other type, far from the plan that
/// asked for it.
const RANGE_SLOT_NOT_INT_OF_WIDTH: &str =
    "apply_fn_plan: a range names a slot that is not an integer of its width";

/// `dereferenceable` or `align` names a slot that is not a pointer. LLVM's
/// verifier rejects both on any other type, far from the plan that asked.
const POINTER_ATTRIBUTE_ON_NON_POINTER: &str =
    "apply_fn_plan: dereferenceable or align names a slot that is not a pointer";

/// Refuse `dereferenceable` and `align` on a parameter or a return that is not
/// a pointer.
fn check_pointer_attributes(function: Function<'_>, plan: &FnAttrPlan) -> IrResult<()> {
    let signature = function.repr();
    let params = signature.params();
    let named = plan
        .params
        .iter()
        .filter(|p| p.dereferenceable.is_some() || p.align.is_some())
        .map(|p| ("parameter", params.get(p.slot as usize).copied()));
    let result = (plan.ret.dereferenceable.is_some() || plan.ret.align.is_some())
        .then(|| ("return", signature.returns()));
    for (position, slot) in named.chain(result) {
        if slot.is_none_or(|repr| repr.as_pointer().is_none()) {
            return Err(IrError::shape_detail(
                POINTER_ATTRIBUTE_ON_NON_POINTER,
                format!("the {position} is not a pointer"),
            ));
        }
    }
    Ok(())
}

/// Refuse a `range` whose slot is not an integer of the range's width.
fn check_ranges(function: Function<'_>, plan: &FnAttrPlan) -> IrResult<()> {
    let signature = function.repr();
    let params = signature.params();
    let named = plan
        .params
        .iter()
        .filter_map(|p| Some((p.range?, params.get(p.slot as usize).copied())));
    let result = plan.ret.range.map(|range| (range, signature.returns()));
    for (range, slot) in named.chain(result) {
        if !range.describes(slot) {
            return Err(IrError::shape_detail(
                RANGE_SLOT_NOT_INT_OF_WIDTH,
                format!("a range over {} bits", range.bits().bits()),
            ));
        }
    }
    Ok(())
}

/// Screen `plan` against `function`, attaching nothing. Split out so the read
/// of [`apply_fn_plan`] is "check, then attach" and neither half can quietly
/// grow into the other. It checks what LLVM would reject at `verify()` *and*
/// the one coherence a literal plan can break — two entries for one slot.
pub(crate) fn validate(function: Function<'_>, plan: &FnAttrPlan) -> IrResult<()> {
    let arity = function.param_count();
    if let Some(bad) = plan.params.iter().find(|p| p.slot >= arity) {
        return Err(IrError::shape_detail(
            SLOT_PAST_ARITY,
            format!("slot {} of a function taking {arity} parameters", bad.slot),
        ));
    }
    if let Some(slot) = duplicate_slot(&plan.params) {
        return Err(IrError::shape_detail(
            DUPLICATE_SLOT,
            format!("slot {slot} is claimed by two entries"),
        ));
    }
    if let Some(bad) = plan
        .allocsize
        .iter()
        .flat_map(|a| [Some(a.elt_size_arg), a.num_elts_arg])
        .flatten()
        .find(|slot| *slot >= arity)
    {
        return Err(IrError::shape_detail(
            ALLOCSIZE_SLOT_PAST_ARITY,
            format!("argument {bad} of a function taking {arity} parameters"),
        ));
    }
    // `allocsize` reads its operands as sizes: a pointer there is not a valid
    // attribute, and the allocator door already refuses it; the generic door
    // holds the same line.
    let params = function.repr().params();
    if let Some(bad) = plan
        .allocsize
        .iter()
        .flat_map(|a| [Some(a.elt_size_arg), a.num_elts_arg])
        .flatten()
        .find(|slot| {
            params
                .get(*slot as usize)
                .is_none_or(|p| p.as_int().is_none())
        })
    {
        return Err(IrError::shape_detail(
            ALLOCSIZE_ARG_NOT_INT,
            format!("argument {bad} is not an integer"),
        ));
    }
    check_pointer_attributes(function, plan)?;
    check_ranges(function, plan)
}

/// The first slot two parameter entries claim, if any. A plan is tiny — one
/// entry per parameter — so the scan is a linear walk over the slots already
/// seen, not a set sized for a table it will never hold.
fn duplicate_slot(params: &[ParamAttrPlan]) -> Option<u32> {
    let mut seen: Vec<u32> = Vec::with_capacity(params.len());
    for p in params {
        if seen.contains(&p.slot) {
            return Some(p.slot);
        }
        seen.push(p.slot);
    }
    None
}
