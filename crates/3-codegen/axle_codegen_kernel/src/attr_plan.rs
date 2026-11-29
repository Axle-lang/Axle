//! An LLVM attribute set as **data**, computed before it is applied.
//!
//! Attributes are derived from many independent facts — purity, nullness,
//! escape, allocation shape, calling convention — and a back-end that
//! attaches each one at the moment it derives it ends up with a chain of
//! stamping calls whose order is tacit and whose result can only be
//! inspected by parsing the printed IR back. Both of those are testability
//! problems that become correctness problems: an attribute landing on the
//! wrong parameter slot reads the same in a substring search as one landing
//! on the right slot.
//!
//! [`FnAttrPlan`] splits the derivation from the effect. Deriving produces a
//! plain value with `PartialEq`, so a test asserts an *equality of plans*
//! and fails the moment a derivation changes policy — no LLVM context
//! needed, no IR text parsed. [`apply_fn_plan`] is then the one site that
//! attaches anything to a *declaration* — the per-attribute appliers beneath it
//! are crate-private — and the only place where an operand LLVM would reject (a
//! parameter slot or an `allocsize` argument past the function's arity) is
//! caught as a typed error rather than at a `verify()` far downstream. A refusal
//! leaves nothing attached, which a derivation attaching as it went could not
//! offer.
//!
//! A *call site* is the one thing the plan does not model, and
//! `apply_call_param_align` is its own door.
//!
//! R-09: the plan describes LLVM attributes, not source-language facts.
//! *Which* attributes a function deserves stays entirely the back-end's
//! decision — this is the vocabulary it writes that decision in.

use crate::attributes::{
    apply_fn_alloc_kind, apply_fn_allocsize, apply_fn_attr, apply_fn_memory_effect,
    apply_fn_string, apply_param_align, apply_param_attr, apply_param_dereferenceable,
    apply_param_range, apply_return_align, apply_return_attr, apply_return_dereferenceable,
    apply_return_range, set_call_conv, AllocFnKind, AttrKind, MemoryEffectSpec, ProvenAlignment,
    ValueRange,
};
use crate::builder::{Function, Types};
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

/// `allocsize(elt_size_arg[, num_elts_arg])` — the argument *indices* LLVM
/// reads the allocation size from, not the size itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AllocSizePlan {
    /// Index of the argument holding the element size.
    pub elt_size_arg: u32,
    /// Index of the argument holding the element count, for a `calloc`-
    /// shaped allocator. `None` is the single-argument `malloc` shape.
    pub num_elts_arg: Option<u32>,
}

impl AllocSizePlan {
    /// The `malloc` shape: argument `arg` holds the byte count.
    pub const fn bytes(arg: u32) -> Self {
        Self {
            elt_size_arg: arg,
            num_elts_arg: None,
        }
    }

    /// The `calloc` shape: `size_arg` holds one element's size, `count_arg`
    /// how many.
    ///
    /// Size first, which is both the field order above and LLVM's own —
    /// `allocsize(<EltSizeParam>[, <NumElemsParam>])`. The two indices are
    /// what an allocator's declaration swaps (libc's `calloc(nmemb, size)`
    /// counts from argument 0 and sizes from argument 1), so a pair written
    /// in a third order would read the same either way round with nothing to
    /// catch the inversion.
    pub const fn elements(size_arg: u32, count_arg: u32) -> Self {
        Self {
            elt_size_arg: size_arg,
            num_elts_arg: Some(count_arg),
        }
    }
}

/// Everything one parameter position deserves.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ParamAttrPlan {
    /// The LLVM parameter index this applies to — already in the callee's
    /// own numbering, so a back-end with an implicit leading argument has
    /// resolved that before building the plan.
    pub slot: u32,
    /// Zero-payload attributes (`nonnull`, `noalias`, `readonly`, …).
    pub attrs: Vec<AttrKind>,
    /// `dereferenceable(n)`: the pointer addresses at least `n` bytes of a
    /// live allocation. Overstating `n` is undefined behaviour on the first
    /// speculated load — the bound is the back-end's claim.
    pub dereferenceable: Option<u64>,
    /// `align(n)`: proof that the pointer is aligned to `n` bytes — a
    /// [`ProvenAlignment`], so the operand is a non-zero power of two within
    /// LLVM's range by construction and no malformed value can reach the
    /// attachment. The caller still owes the proof's *soundness*: an over-stated
    /// alignment is undefined behaviour on the first access, and the cap on what
    /// may be claimed belongs to the proof, not to this plan.
    pub align: Option<ProvenAlignment>,
    /// `range(iN lo, hi)`: every value passed in this integer slot lies in the
    /// set. A [`ValueRange`] is never empty or full, but the *promise* is the
    /// back-end's: a caller that can break it makes the argument `poison`.
    pub range: Option<ValueRange>,
}

/// Everything the return position deserves.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ReturnAttrPlan {
    /// Zero-payload attributes (`noalias`, `nonnull`, `noundef`).
    pub attrs: Vec<AttrKind>,
    /// `dereferenceable(n)` on the returned pointer — see
    /// [`ParamAttrPlan::dereferenceable`].
    pub dereferenceable: Option<u64>,
    /// `align(n)` on the returned pointer — the pointee's ABI alignment.
    pub align: Option<ProvenAlignment>,
    /// `range(iN lo, hi)` on the returned integer — see [`ParamAttrPlan::range`].
    pub range: Option<ValueRange>,
}

/// The whole attribute set of one function, as data.
///
/// A `Vec` is enough for the zero-payload attributes: LLVM's attachment
/// order carries no meaning, so the plan does not have to model one. What
/// the plan *does* model is which position each attribute lands on, which
/// is what an IR substring search cannot check.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FnAttrPlan {
    /// Zero-payload function attributes (`nounwind`, `cold`, `willreturn`, …).
    pub fn_attrs: Vec<AttrKind>,
    /// `memory(…)`, when the function's effects are known. Leaving it
    /// `None` states nothing, which is LLVM's implicit full read-write —
    /// strictly better than attaching a redundant attribute.
    pub memory: Option<MemoryEffectSpec>,
    /// `allocsize(…)`, for an allocator.
    pub allocsize: Option<AllocSizePlan>,
    /// `allockind(…)`, the role an allocator-model function plays, named by one
    /// of [`AllocFnKind`]'s constants. A set LLVM's verifier rejects has no
    /// constant to be.
    pub alloc_kind: Option<AllocFnKind>,
    /// String attributes (`"target-cpu"`, `"target-features"`, …).
    pub strings: Vec<(String, String)>,
    /// Numeric calling convention. **The call sites must carry the same
    /// one**: a decl/site mismatch is undefined behaviour, and the plan
    /// holds the value so both sides can read one source.
    pub call_conv: Option<u32>,
    /// Per-parameter attributes.
    pub params: Vec<ParamAttrPlan>,
    /// Return-position attributes.
    pub ret: ReturnAttrPlan,
}

impl FnAttrPlan {
    /// The plan entry for parameter `slot`, created empty if absent.
    ///
    /// Several independent derivations contribute to one parameter (one
    /// knows it is non-null, another knows its alignment); routing them all
    /// through this keeps them merging into a single entry instead of
    /// appending competing ones that would each be applied in turn.
    pub fn param(&mut self, slot: u32) -> &mut ParamAttrPlan {
        if let Some(idx) = self.params.iter().position(|p| p.slot == slot) {
            return &mut self.params[idx];
        }
        self.params.push(ParamAttrPlan {
            slot,
            ..Default::default()
        });
        let last = self.params.len() - 1;
        &mut self.params[last]
    }
}

/// The refusal when a would-be allocator does not return a pointer.
pub(crate) const ERR_ALLOCATOR_RETURNS_NON_POINTER: &str =
    "allocator attributes need a pointer-returning callee";

/// The refusal when parameter 0 — the one `allocsize(0)` names as the byte
/// count — is not an integer.
pub(crate) const ERR_ALLOCATOR_SIZE_PARAM_NOT_INT: &str =
    "allocator attributes need an integer size in parameter 0";

/// The attribute set LLVM reads off a libc `malloc`: a `noalias` result of
/// `allocsize(0)` bytes, from a callee that neither unwinds, frees, nor fails
/// to return.
///
/// A back-end that routes its allocations through its own entry point loses
/// every one of those facts, and with them what its callers were optimised
/// against: that a fresh block aliases nothing live. Written as a plan rather
/// than as a sequence of calls so the role is a *value* — comparable, and
/// testable by equality instead of by searching printed IR.
///
/// `allockind` and `alloc-family` are deliberately not part of it. They pair an
/// allocator with a deallocator so LLVM can delete a dead allocation, and only
/// the caller knows whether its release path is the one such a pairing would
/// name — claiming the role for an allocator released by some other symbol
/// asserts a relationship that does not hold. A caller that does know sets
/// [`FnAttrPlan::alloc_kind`] and the family string itself.
pub fn allocator_plan() -> FnAttrPlan {
    FnAttrPlan {
        fn_attrs: vec![AttrKind::Nounwind, AttrKind::Nofree, AttrKind::Willreturn],
        allocsize: Some(AllocSizePlan::bytes(0)),
        ret: ReturnAttrPlan {
            attrs: vec![AttrKind::Noalias],
            ..Default::default()
        },
        ..Default::default()
    }
}

/// Stamp [`allocator_plan`] on a declaration that can bear it.
///
/// # Errors
///
/// [`IrError::IllegalArgument`] when the callee is not allocator-shaped: the
/// plan describes *an allocator*, so a callee returning something other than a
/// pointer, or whose parameter 0 is not the integer `allocsize(0)` names as the
/// byte count, is a mis-stamp. The second is not even valid IR. Refusing at the
/// call is the difference between a diagnostic and a module the verifier
/// rejects a hundred lines later.
pub fn apply_allocator_attrs<'ctx>(types: Types<'ctx>, function: Function<'ctx>) -> IrResult<()> {
    let signature = function.repr();
    if signature.returns().is_none_or(|r| r.as_pointer().is_none()) {
        return Err(IrError::IllegalArgument {
            what: ERR_ALLOCATOR_RETURNS_NON_POINTER,
            got: function.name(),
        });
    }
    if signature
        .params()
        .first()
        .is_none_or(|p| p.as_int().is_none())
    {
        return Err(IrError::IllegalArgument {
            what: ERR_ALLOCATOR_SIZE_PARAM_NOT_INT,
            got: function.name(),
        });
    }
    apply_fn_plan(types, function, &allocator_plan())
}

/// Attach `plan` to `function`. The one site in the attribute path that
/// touches inkwell.
///
/// Nothing is attached for an empty plan — the default plan is "state
/// nothing", not "state the defaults".
///
/// **The whole plan is screened before the first attribute is attached.**
/// The plan is data and it is complete, so every operand LLVM could reject
/// is knowable up front; checking each one at its own attachment site would
/// leave a half-attributed function behind on the first refusal, and a
/// function carrying *some* of a rejected attribute set is a state no caller
/// can reason about. Validating first makes the operation atomic, which is
/// what the module doc claims for it.
///
/// Slot coherence is checked, not assumed: [`FnAttrPlan::param`] is the merge
/// door, but the fields are `pub` and the type derives `Default`, so a literal
/// aggregate reaches a duplicate without it, and applying both entries would
/// land the second on top of the first.
///
/// # Errors
/// [`IrError::Shape`] when a parameter slot or an `allocsize` operand is past
/// the function's arity, or when two parameter entries claim the same slot. In
/// every case the function is left exactly as it was found.
pub fn apply_fn_plan<'ctx>(
    types: Types<'ctx>,
    function: Function<'ctx>,
    plan: &FnAttrPlan,
) -> IrResult<()> {
    validate(function, plan)?;

    for kind in &plan.fn_attrs {
        apply_fn_attr(types, function, *kind);
    }
    if let Some(effect) = plan.memory {
        apply_fn_memory_effect(types, function, effect);
    }
    if let Some(alloc) = plan.allocsize {
        apply_fn_allocsize(types, function, alloc.elt_size_arg, alloc.num_elts_arg);
    }
    if let Some(kind) = plan.alloc_kind {
        apply_fn_alloc_kind(types, function, kind);
    }
    for (key, value) in &plan.strings {
        apply_fn_string(types, function, key, value);
    }
    if let Some(conv) = plan.call_conv {
        set_call_conv(function, conv);
    }

    for param in &plan.params {
        for kind in &param.attrs {
            apply_param_attr(types, function, *kind, param.slot);
        }
        if let Some(n) = param.dereferenceable {
            apply_param_dereferenceable(types, function, n, param.slot);
        }
        if let Some(align) = param.align {
            apply_param_align(types, function, align, param.slot);
        }
        if let Some(range) = param.range {
            apply_param_range(types, function, range, param.slot);
        }
    }

    for kind in &plan.ret.attrs {
        apply_return_attr(types, function, *kind);
    }
    if let Some(n) = plan.ret.dereferenceable {
        apply_return_dereferenceable(types, function, n);
    }
    if let Some(align) = plan.ret.align {
        apply_return_align(types, function, align);
    }
    if let Some(range) = plan.ret.range {
        apply_return_range(types, function, range);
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
fn validate(function: Function<'_>, plan: &FnAttrPlan) -> IrResult<()> {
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
