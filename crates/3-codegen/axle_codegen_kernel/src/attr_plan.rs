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
//! non-power-of-two `align`, a slot past the function's arity) is caught as a
//! typed error rather than at a `verify()` far downstream. A refusal leaves
//! nothing attached, which a derivation attaching as it went could not offer.
//!
//! A *call site* is the one thing the plan does not model, and
//! `apply_call_param_align` is its own door.
//!
//! R-09: the plan describes LLVM attributes, not source-language facts.
//! *Which* attributes a function deserves stays entirely the back-end's
//! decision — this is the vocabulary it writes that decision in.

use inkwell::context::Context;
use inkwell::values::FunctionValue;

use crate::attributes::{
    align_is_representable, apply_fn_allocsize, apply_fn_attr, apply_fn_memory_effect,
    apply_fn_string, apply_param_align, apply_param_attr, apply_param_dereferenceable,
    apply_return_attr, apply_return_dereferenceable, set_call_conv, AttrKind, MemoryEffectSpec,
    ERR_ALIGN_DOMAIN,
};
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
    /// `align(n)`: a non-zero power of two the pointer is *actually*
    /// aligned to. Overstating it is undefined behaviour on the first
    /// access; a malformed `n` is refused by [`apply_fn_plan`].
    pub align: Option<u64>,
}

/// Everything the return position deserves.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ReturnAttrPlan {
    /// Zero-payload attributes (`noalias`, `nonnull`, `noundef`).
    pub attrs: Vec<AttrKind>,
    /// `dereferenceable(n)` on the returned pointer — see
    /// [`ParamAttrPlan::dereferenceable`].
    pub dereferenceable: Option<u64>,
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
/// The `alloc-family` / `allockind` **string** attributes are deliberately not
/// part of it. They exist to pair an allocator with a deallocator so LLVM can
/// delete a dead pair, and only the caller knows whether its release path is
/// the one such a pairing would name — claiming the family for an allocator
/// released by some other symbol asserts a relationship that does not hold.
pub fn allocator_plan() -> FnAttrPlan {
    FnAttrPlan {
        fn_attrs: vec![AttrKind::Nounwind, AttrKind::Nofree, AttrKind::Willreturn],
        allocsize: Some(AllocSizePlan::bytes(0)),
        ret: ReturnAttrPlan {
            attrs: vec![AttrKind::Noalias],
            dereferenceable: None,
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
pub fn apply_allocator_attrs<'ctx>(
    context: &'ctx Context,
    llvm_fn: FunctionValue<'ctx>,
) -> IrResult<()> {
    let ty = llvm_fn.get_type();
    if !ty.get_return_type().is_some_and(|r| r.is_pointer_type()) {
        return Err(IrError::IllegalArgument {
            what: ERR_ALLOCATOR_RETURNS_NON_POINTER,
            got: llvm_fn.get_name().to_string_lossy().into_owned(),
        });
    }
    if !ty
        .get_param_types()
        .first()
        .is_some_and(|p| p.is_int_type())
    {
        return Err(IrError::IllegalArgument {
            what: ERR_ALLOCATOR_SIZE_PARAM_NOT_INT,
            got: llvm_fn.get_name().to_string_lossy().into_owned(),
        });
    }
    apply_fn_plan(context, llvm_fn, &allocator_plan())
}

/// Attach `plan` to `llvm_fn`. The one site in the attribute path that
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
/// Slot coherence needs no check: [`FnAttrPlan::param`] is the only way to
/// reach a [`ParamAttrPlan`], and it merges into the existing entry for a
/// slot rather than appending a competing one.
///
/// # Errors
/// [`IrError::Shape`](crate::ir::IrError::Shape) when a parameter slot or an `allocsize` operand is past
/// the function's arity, or when an `align` operand is not a non-zero power of
/// two within LLVM's range. In every case the function is left exactly as it
/// was found.
pub fn apply_fn_plan<'ctx>(
    context: &'ctx Context,
    llvm_fn: FunctionValue<'ctx>,
    plan: &FnAttrPlan,
) -> IrResult<()> {
    validate(llvm_fn, plan)?;

    for kind in &plan.fn_attrs {
        apply_fn_attr(context, llvm_fn, *kind);
    }
    if let Some(effect) = plan.memory {
        apply_fn_memory_effect(context, llvm_fn, effect);
    }
    if let Some(alloc) = plan.allocsize {
        apply_fn_allocsize(context, llvm_fn, alloc.elt_size_arg, alloc.num_elts_arg);
    }
    for (key, value) in &plan.strings {
        apply_fn_string(context, llvm_fn, key, value);
    }
    if let Some(conv) = plan.call_conv {
        set_call_conv(llvm_fn, conv);
    }

    for param in &plan.params {
        for kind in &param.attrs {
            apply_param_attr(context, llvm_fn, *kind, param.slot);
        }
        if let Some(n) = param.dereferenceable {
            apply_param_dereferenceable(context, llvm_fn, n, param.slot);
        }
        if let Some(n) = param.align {
            // `validate` has already screened the operand; this re-checks it
            // rather than assuming the bound a second time, and the `?` is
            // unreachable by construction.
            apply_param_align(context, llvm_fn, n, param.slot)?;
        }
    }

    for kind in &plan.ret.attrs {
        apply_return_attr(context, llvm_fn, *kind);
    }
    if let Some(n) = plan.ret.dereferenceable {
        apply_return_dereferenceable(context, llvm_fn, n);
    }
    Ok(())
}

/// Screen every operand of `plan` LLVM could reject against `llvm_fn`,
/// attaching nothing. Split out so the read of [`apply_fn_plan`] is
/// "check, then attach" and neither half can quietly grow into the other.
fn validate(llvm_fn: FunctionValue<'_>, plan: &FnAttrPlan) -> IrResult<()> {
    let arity = llvm_fn.count_params();
    if let Some(bad) = plan.params.iter().find(|p| p.slot >= arity) {
        return Err(IrError::shape_detail(
            SLOT_PAST_ARITY,
            format!("slot {} of a function taking {arity} parameters", bad.slot),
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
    if let Some((slot, n)) = plan
        .params
        .iter()
        .filter_map(|p| p.align.map(|n| (p.slot, n)))
        .find(|(_, n)| !align_is_representable(*n))
    {
        return Err(IrError::shape_detail(
            ERR_ALIGN_DOMAIN,
            format!("slot {slot} got {n}"),
        ));
    }
    Ok(())
}
