//! LLVM attribute attachment — Layer 0 (L0 KERNEL).
//!
//! The HIR-agnostic **mechanism** for stamping LLVM enum / string /
//! integer-valued attributes on functions, parameters, return slots and
//! direct call sites, plus the calling-convention setter. A back-end
//! decides *which* attribute a given function earns (reading the HIR);
//! this module only *attaches* the one it is told to, behind a closed
//! [`AttrKind`] enum so the LLVM spelling can never be a stray literal.
//!
//! Entry: an inkwell `FunctionValue` / `CallSiteValue` plus a typed
//! [`AttrKind`] (or a numeric operand for the integer-valued forms).
//! Exit: the attribute installed at the requested position.
//!
//! **Why a closed enum, not a `&str` name + kind-id lookup.** Inkwell
//! resolves an enum attribute through `Attribute::get_named_enum_kind_id`,
//! which returns id `0` for a spelling the linked LLVM build does not
//! know — a typo, or an attribute renamed across LLVM versions. Driving
//! that lookup off a free `&str` meant an unknown spelling produced a
//! `create_enum_attribute(0, …)` that silently attached nothing in
//! release (the guarding `debug_assert!` fired only in debug), stripping
//! the optimisation hint with no diagnostic. [`AttrKind`] closes the set
//! to spellings LLVM 21 (pinned by inkwell's `llvm21-1`) is guaranteed to
//! expose, so every kind id resolves non-zero: kind `0` is structurally
//! unreachable and there is no silent-no-op branch to hide behind. The
//! tests attach each attribute and read it back out of the printed IR —
//! the standing proof that the spelling still resolves.
//!
//! R-09: this module names no Axle domain type. The `memory(…)` effect is
//! expressed as a kernel-native [`MemoryEffectSpec`] over LLVM's own three
//! memory locations; a back-end maps its semantic effect onto it and owns
//! the decision to skip the attach entirely.

use inkwell::attributes::{Attribute, AttributeLoc};
use inkwell::context::Context;
use inkwell::values::{CallSiteValue, FunctionValue};

use crate::builder::{IrError, IrResult};

/// LLVM spelling of the integer-valued `allocsize` function attribute.
const SPELL_ALLOCSIZE: &str = "allocsize";
/// LLVM spelling of the typed `memory(…)` function attribute.
const SPELL_MEMORY: &str = "memory";
/// LLVM spelling of the integer-valued `dereferenceable` param attribute.
const SPELL_DEREFERENCEABLE: &str = "dereferenceable";
/// LLVM spelling of the allocator form: `n` live bytes, or null.
const SPELL_DEREFERENCEABLE_OR_NULL: &str = "dereferenceable_or_null";
/// LLVM spelling of the integer-valued `align` param attribute.
const SPELL_ALIGN: &str = "align";

/// A closed set of the zero-payload LLVM enum attributes the back-end
/// attaches, each mapping to a spelling LLVM 21 is guaranteed to expose.
///
/// The kind is position-independent: the same `AttrKind` is legal on a
/// function, a parameter, a return slot or a call site — the position is
/// chosen by *which* apply function receives it, mirroring LLVM's model
/// where an attribute id is separate from its `AttributeLoc`. The
/// integer-valued attributes (`allocsize`, `memory`, `dereferenceable`,
/// `align`) are not members: they carry an operand and have dedicated
/// apply functions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttrKind {
    /// `nounwind` — the function never raises an exception.
    Nounwind,
    /// `noreturn` — control never returns to the caller.
    Noreturn,
    /// `nofree` — the function frees no memory reachable through its args.
    Nofree,
    /// `nosync` — the function performs no cross-thread synchronisation.
    Nosync,
    /// `willreturn` — every call that begins eventually returns.
    Willreturn,
    /// `mustprogress` — the function is required to make forward progress.
    Mustprogress,
    /// `inlinehint` — the function is a good inlining candidate.
    Inlinehint,
    /// `alwaysinline` — the inliner must inline every call.
    Alwaysinline,
    /// `noinline` — the inliner must never inline this function. Keeps a
    /// helper out-of-line so a loop-invariant call to it can be hoisted as a
    /// single call (rather than inlined into the loop, dragging its body's
    /// own control flow with it).
    Noinline,
    /// `cold` — rarely executed (throw / panic / abort path); drives
    /// cold-block layout and discourages inlining.
    Cold,
    /// `speculatable` — the function has no side effects and can be
    /// safely executed unconditionally (even on a path that would not
    /// otherwise call it). Lets LICM hoist a loop-invariant call out of a
    /// conditionally-executed block into the preheader.
    Speculatable,
    /// `nonnull` — the pointer (param or return) is never null.
    Nonnull,
    /// `noundef` — the value is never `undef` / `poison`.
    Noundef,
    /// `noalias` — the pointer is based on no other reachable pointer.
    Noalias,
    /// `readonly` (param) — the function never writes through this pointer.
    ReadonlyParam,
    /// `writeonly` (param) — the function never reads this pointer's pointee.
    WriteonlyParam,
    /// `captures(none)` (param) — no copy of the pointer outlives the call.
    /// LLVM 21 spelling of the retired standalone `nocapture` attribute;
    /// the empty capture set is its integer payload `0`.
    CapturesNone,
}

impl AttrKind {
    /// The exact LLVM IR spelling `Attribute::get_named_enum_kind_id`
    /// accepts for this kind.
    fn spelling(self) -> &'static str {
        match self {
            AttrKind::Nounwind => "nounwind",
            AttrKind::Noreturn => "noreturn",
            AttrKind::Nofree => "nofree",
            AttrKind::Nosync => "nosync",
            AttrKind::Willreturn => "willreturn",
            AttrKind::Mustprogress => "mustprogress",
            AttrKind::Inlinehint => "inlinehint",
            AttrKind::Alwaysinline => "alwaysinline",
            AttrKind::Noinline => "noinline",
            AttrKind::Cold => "cold",
            AttrKind::Speculatable => "speculatable",
            AttrKind::Nonnull => "nonnull",
            AttrKind::Noundef => "noundef",
            AttrKind::Noalias => "noalias",
            AttrKind::ReadonlyParam => "readonly",
            AttrKind::WriteonlyParam => "writeonly",
            AttrKind::CapturesNone => "captures",
        }
    }
}

/// Per-location access kind, with LLVM `MemoryEffects` semantics:
/// the two low bits LLVM packs for each memory location.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// The location is never touched.
    None,
    /// The location is only read.
    Read,
    /// The location is only written.
    Write,
    /// The location is both read and written.
    ReadWrite,
}

impl Access {
    /// The 2-bit LLVM encoding (NoAccess=0, Read=1, Write=2, ReadWrite=3).
    fn bits(self) -> u64 {
        match self {
            Access::None => 0,
            Access::Read => 1,
            Access::Write => 2,
            Access::ReadWrite => 3,
        }
    }
}

/// The **four** memory locations LLVM's `memory(…)` attribute distinguishes,
/// each with its own [`Access`]. Packs to the operand of the `memory` enum
/// attribute; a back-end maps its semantic effect onto this and decides itself
/// whether an attach is worthwhile (LLVM's implicit default is full read-write
/// everywhere).
///
/// **The field order and the pack shifts are LLVM's location numbering
/// (`llvm/Support/ModRef.h`): `ArgMem=0`, `InaccessibleMem=1`, `ErrnoMem=2`,
/// `Other=3`, each a 2-bit field at bit `2*loc`.** `Other` (bit 6) is globals /
/// module state / captured pointers — the location an under-claim of which is a
/// silent miscompile (LLVM hoisting a store to a global across the call), so it
/// is a distinct field, never conflated with `errno`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoryEffectSpec {
    /// Access to memory reachable through the function's pointer arguments
    /// (`ArgMem`, location 0).
    pub argmem: Access,
    /// Access to memory not accessible through any IR value — runtime-internal
    /// state, thread-locals (`InaccessibleMem`, location 1).
    pub inaccessible: Access,
    /// Access to `errno` (`ErrnoMem`, location 2). Distinct from `Other`: a
    /// libm call touches `errno` but no caller global.
    pub errno: Access,
    /// Access to any **other** memory — globals, module state, captured
    /// pointers (`Other`, location 3). An under-claim here lets LLVM reorder a
    /// global store across the call: a silent miscompile.
    pub other: Access,
}

impl MemoryEffectSpec {
    /// LLVM `MemoryEffects::toIntValue` encoding — each location's 2-bit access
    /// kind at bit `2*loc`:
    /// `argmem | (inaccessible << 2) | (errno << 4) | (other << 6)`.
    pub fn pack(self) -> u64 {
        self.argmem.bits()
            | (self.inaccessible.bits() << 2)
            | (self.errno.bits() << 4)
            | (self.other.bits() << 6)
    }
}

/// Build the zero-payload enum attribute for `kind` in `context`. The
/// kind id resolves non-zero for every [`AttrKind`] variant on the pinned
/// LLVM build, so no fallible / no-op branch exists.
fn enum_attr(context: &Context, kind: AttrKind) -> Attribute {
    let id = Attribute::get_named_enum_kind_id(kind.spelling());
    context.create_enum_attribute(id, 0)
}

/// Build an integer-valued enum attribute (`spelling(value)`), used by the
/// operand-carrying attributes whose spellings live outside [`AttrKind`].
fn valued_attr(context: &Context, spelling: &str, value: u64) -> Attribute {
    let id = Attribute::get_named_enum_kind_id(spelling);
    context.create_enum_attribute(id, value)
}

/// LLVM's ceiling on an `align` operand: alignments are stored as an
/// exponent, so `1 << 32` is the largest expressible value.
const MAX_ALIGN: u64 = 1 << 32;

/// The refusal an out-of-domain `align` operand earns, worded once for the
/// declaration and call-site forms.
pub(crate) const ERR_ALIGN_DOMAIN: &str =
    "align(n): n must be a non-zero power of two, at most 2^32";

/// `true` when `n` is an `align` operand LLVM can represent.
///
/// The predicate half of [`require_representable_align`], exposed so a
/// caller holding a whole attribute set as data ([`crate::FnAttrPlan`]) can
/// screen every operand *before* attaching the first one, instead of
/// discovering the bad one mid-application.
pub(crate) fn align_is_representable(n: u64) -> bool {
    n != 0 && n.is_power_of_two() && n <= MAX_ALIGN
}

/// Refuse an `align` operand LLVM cannot represent.
///
/// `align 0` and `align 3` are not "conservative alignments" — LLVM requires
/// a non-zero power of two and rejects anything else at `verify()`, i.e.
/// after the whole module is built and far from the site that computed the
/// number. Checking here turns a late verifier abort into a typed error at
/// the stamping site. (An alignment that is well-formed but *overstated*
/// remains the caller's obligation: it is UB at the first misaligned access
/// and nothing structural can catch it.)
fn require_representable_align(n: u64) -> IrResult<()> {
    if !align_is_representable(n) {
        return Err(IrError::shape_detail(ERR_ALIGN_DOMAIN, format!("got {n}")));
    }
    Ok(())
}

/// Attach a zero-payload enum attribute (`nounwind`, `cold`, …) to the
/// function itself.
pub fn apply_fn_attr<'ctx>(context: &'ctx Context, llvm_fn: FunctionValue<'ctx>, kind: AttrKind) {
    llvm_fn.add_attribute(AttributeLoc::Function, enum_attr(context, kind));
}

/// Attach `allocsize(elt_size_arg [, num_elts_arg])` to `llvm_fn`.
///
/// LLVM packs the two argument indices into the attribute's `u64` value —
/// `(elt_size << 32) | num_elts`, with `num_elts = 0xFFFFFFFF` meaning
/// "no count argument" (single-arg `allocsize(elt_size)`, the `malloc`
/// shape). The two-argument form is for `calloc`-like allocators.
pub fn apply_fn_allocsize<'ctx>(
    context: &'ctx Context,
    llvm_fn: FunctionValue<'ctx>,
    elt_size_arg: u32,
    num_elts_arg: Option<u32>,
) {
    let num_elts = num_elts_arg.unwrap_or(u32::MAX) as u64;
    let value = ((elt_size_arg as u64) << 32) | num_elts;
    llvm_fn.add_attribute(
        AttributeLoc::Function,
        valued_attr(context, SPELL_ALLOCSIZE, value),
    );
}

/// Attach the typed `memory(…)` attribute to `llvm_fn` from a packed
/// [`MemoryEffectSpec`]. The caller owns the decision to attach at all:
/// an effect that equals LLVM's implicit default (full read-write) is
/// better expressed by *not* calling this than by attaching a redundant
/// attribute.
pub fn apply_fn_memory_effect<'ctx>(
    context: &'ctx Context,
    llvm_fn: FunctionValue<'ctx>,
    effect: MemoryEffectSpec,
) {
    llvm_fn.add_attribute(
        AttributeLoc::Function,
        valued_attr(context, SPELL_MEMORY, effect.pack()),
    );
}

/// Attach a string key/value attribute (`"frame-pointer"="all"`, …) to
/// the function. String attributes are not gated by a kind-id table, so
/// this always succeeds.
pub fn apply_fn_string<'ctx>(
    context: &'ctx Context,
    llvm_fn: FunctionValue<'ctx>,
    key: &str,
    value: &str,
) {
    let attr = context.create_string_attribute(key, value);
    llvm_fn.add_attribute(AttributeLoc::Function, attr);
}

/// Attach a zero-payload enum attribute (`nonnull`, `noalias`, `readonly`,
/// `captures`, …) to parameter `param_idx` of `llvm_fn`.
pub fn apply_param_attr<'ctx>(
    context: &'ctx Context,
    llvm_fn: FunctionValue<'ctx>,
    kind: AttrKind,
    param_idx: u32,
) {
    llvm_fn.add_attribute(AttributeLoc::Param(param_idx), enum_attr(context, kind));
}

/// Attach `dereferenceable(n)` to parameter `param_idx` — the pointer
/// addresses at least `n` bytes of a live allocation, letting LLVM
/// speculate / hoist loads through it. The caller guarantees `n` is a
/// sound lower bound (an over-stated `n` is UB on a speculative load).
pub fn apply_param_dereferenceable<'ctx>(
    context: &'ctx Context,
    llvm_fn: FunctionValue<'ctx>,
    n: u64,
    param_idx: u32,
) {
    llvm_fn.add_attribute(
        AttributeLoc::Param(param_idx),
        valued_attr(context, SPELL_DEREFERENCEABLE, n),
    );
}

/// Attach `align(n)` to parameter `param_idx` — the pointer is known to be
/// `n`-byte aligned, letting LLVM emit aligned / vectorised accesses. The
/// caller guarantees `n` is a true lower bound (an over-stated alignment
/// is UB on the first misaligned access).
///
/// # Errors
/// [`IrError::Shape`] when `n` is not a non-zero power of two within LLVM's
/// range — a value LLVM would reject at `verify()`, long after this site.
pub fn apply_param_align<'ctx>(
    context: &'ctx Context,
    llvm_fn: FunctionValue<'ctx>,
    n: u64,
    param_idx: u32,
) -> IrResult<()> {
    require_representable_align(n)?;
    llvm_fn.add_attribute(
        AttributeLoc::Param(param_idx),
        valued_attr(context, SPELL_ALIGN, n),
    );
    Ok(())
}

/// Attach a zero-payload enum attribute (`noalias`, `nonnull`, `noundef`)
/// to the return position of `llvm_fn`.
pub fn apply_return_attr<'ctx>(
    context: &'ctx Context,
    llvm_fn: FunctionValue<'ctx>,
    kind: AttrKind,
) {
    llvm_fn.add_attribute(AttributeLoc::Return, enum_attr(context, kind));
}

/// Attach `dereferenceable(n)` to the **return** position — the return
/// mirror of [`apply_param_dereferenceable`], for an allocator whose
/// returned pointer addresses a known minimum of live bytes. Same
/// obligation: `n` is a sound lower bound, and overstating it is UB on a
/// speculated load.
pub fn apply_return_dereferenceable<'ctx>(
    context: &'ctx Context,
    llvm_fn: FunctionValue<'ctx>,
    n: u64,
) {
    llvm_fn.add_attribute(
        AttributeLoc::Return,
        valued_attr(context, SPELL_DEREFERENCEABLE, n),
    );
}

/// Attach `align(n)` to the **return** of a direct call site — an allocator's
/// result, where the alignment is the caller's element alignment rather than
/// anything the callee declared.
pub fn apply_call_return_align<'ctx>(context: &'ctx Context, site: CallSiteValue<'ctx>, n: u32) {
    site.add_attribute(
        AttributeLoc::Return,
        valued_attr(context, SPELL_ALIGN, u64::from(n)),
    );
}

/// Attach `dereferenceable_or_null(n)` to the **return** of a direct call site:
/// the libc contract, where the result addresses `n` live bytes or is null.
///
/// The `_or_null` form and not [`apply_return_dereferenceable`]: an allocator
/// may refuse, and claiming the plain form would let a speculated load through
/// on the refusal path.
pub fn apply_call_return_dereferenceable_or_null<'ctx>(
    context: &'ctx Context,
    site: CallSiteValue<'ctx>,
    n: u64,
) {
    site.add_attribute(
        AttributeLoc::Return,
        valued_attr(context, SPELL_DEREFERENCEABLE_OR_NULL, n),
    );
}

/// Attach a zero-payload enum attribute to parameter `param_idx` of a
/// direct *call site* (as opposed to the callee declaration). The
/// `@llvm.memcpy.inline` / `@llvm.memset.inline` lowerings stamp `align`
/// on their pointer operands this way — use [`apply_call_param_valued`]
/// for the integer-valued forms.
pub fn apply_call_param_attr<'ctx>(
    context: &'ctx Context,
    site: CallSiteValue<'ctx>,
    kind: AttrKind,
    param_idx: u32,
) {
    site.add_attribute(AttributeLoc::Param(param_idx), enum_attr(context, kind));
}

/// Attach `align(n)` to parameter `param_idx` of a direct call site — the
/// call-site mirror of [`apply_param_align`], used by the inline
/// memcpy / memset lowerings to widen the emitted load+store to a vector.
///
/// # Errors
/// [`IrError::Shape`] when `n` is not a non-zero power of two within LLVM's
/// range (see [`apply_param_align`]).
pub fn apply_call_param_align<'ctx>(
    context: &'ctx Context,
    site: CallSiteValue<'ctx>,
    n: u64,
    param_idx: u32,
) -> IrResult<()> {
    require_representable_align(n)?;
    site.add_attribute(
        AttributeLoc::Param(param_idx),
        valued_attr(context, SPELL_ALIGN, n),
    );
    Ok(())
}

/// Set the LLVM calling convention on a function *definition*. `conv` is
/// the numeric convention id (e.g. `fastcc`); the back-end owns the choice
/// and the decl↔call-site symmetry it must preserve.
pub fn set_call_conv(llvm_fn: FunctionValue<'_>, conv: u32) {
    llvm_fn.set_call_conventions(conv);
}

/// Set the LLVM calling convention on a direct *call site* — the mirror of
/// [`set_call_conv`] that keeps a call convention matched to its callee's
/// declaration (a mismatch is undefined behaviour).
pub fn set_call_site_conv(site: CallSiteValue<'_>, conv: u32) {
    site.set_call_convention(conv);
}

#[cfg(test)]
mod tests {
    use super::*;
    use inkwell::context::Context;
    use inkwell::module::Module;
    use inkwell::values::{AnyValue, FunctionValue};
    use inkwell::AddressSpace;

    /// A `void(ptr, ptr)` function so param-position attributes are legal.
    fn two_ptr_fn<'ctx>(module: &Module<'ctx>, name: &str) -> FunctionValue<'ctx> {
        let ctx = module.get_context();
        let ptr = ctx.ptr_type(AddressSpace::default());
        let ty = ctx.void_type().fn_type(&[ptr.into(), ptr.into()], false);
        module.add_function(name, ty, None)
    }

    #[test]
    fn test_apply_fn_attr_nounwind_appears_in_ir() {
        let context = Context::create();
        let module = context.create_module("t");
        let f = two_ptr_fn(&module, "f");
        apply_fn_attr(&context, f, AttrKind::Nounwind);
        apply_fn_attr(&context, f, AttrKind::Cold);
        let ir = module.print_to_string().to_string();
        assert!(
            ir.contains("nounwind"),
            "nounwind must be attached; got:\n{ir}"
        );
        assert!(ir.contains("cold"), "cold must be attached; got:\n{ir}");
        module.verify().expect("module must verify");
    }

    #[test]
    fn test_apply_fn_string_appears_in_ir() {
        let context = Context::create();
        let module = context.create_module("t");
        let f = two_ptr_fn(&module, "f");
        apply_fn_string(&context, f, "frame-pointer", "all");
        let ir = module.print_to_string().to_string();
        assert!(
            ir.contains("\"frame-pointer\"=\"all\""),
            "string attribute must round-trip; got:\n{ir}"
        );
        module.verify().expect("module must verify");
    }

    #[test]
    fn test_memory_effect_pack_readonly_matches_expected_bits() {
        // ReadOnly everywhere: Read (=1) in all FOUR 2-bit slots →
        // 1 | (1<<2) | (1<<4) | (1<<6) = 1 | 4 | 16 | 64 = 85 (LLVM's
        // `memory(read)`). `other` (globals) at bit 6 must be set.
        let spec = MemoryEffectSpec {
            argmem: Access::Read,
            inaccessible: Access::Read,
            errno: Access::Read,
            other: Access::Read,
        };
        assert_eq!(spec.pack(), 85);
        // ArgMem-write only: Write (=2) in argmem, NoAccess elsewhere → 2.
        let arg_write = MemoryEffectSpec {
            argmem: Access::Write,
            inaccessible: Access::None,
            errno: Access::None,
            other: Access::None,
        };
        assert_eq!(arg_write.pack(), 2);
        // `other` (globals) sits at bit 6, NOT bit 4 (errnomem): an
        // other-only Read is 64, distinct from an errno-only Read (16).
        let other_only = MemoryEffectSpec {
            argmem: Access::None,
            inaccessible: Access::None,
            errno: Access::None,
            other: Access::Read,
        };
        assert_eq!(other_only.pack(), 64);
        let errno_only = MemoryEffectSpec {
            argmem: Access::None,
            inaccessible: Access::None,
            errno: Access::Read,
            other: Access::None,
        };
        assert_eq!(errno_only.pack(), 16);
    }

    #[test]
    fn test_apply_fn_memory_effect_attaches_memory_attribute() {
        let context = Context::create();
        let module = context.create_module("t");
        let f = two_ptr_fn(&module, "f");
        apply_fn_memory_effect(
            &context,
            f,
            MemoryEffectSpec {
                argmem: Access::Read,
                inaccessible: Access::None,
                errno: Access::None,
                other: Access::None,
            },
        );
        let ir = module.print_to_string().to_string();
        assert!(
            ir.contains("memory("),
            "memory(…) must be attached; got:\n{ir}"
        );
        module.verify().expect("module must verify");
    }

    #[test]
    fn test_apply_param_attr_lands_at_requested_index() {
        let context = Context::create();
        let module = context.create_module("t");
        let f = two_ptr_fn(&module, "f");
        // A body makes `f` a definition, so its params print as `%0` / `%1`
        // (a bare declaration prints `declare void @f(ptr, ptr nonnull)` with no
        // value names, and the index assertion could not observe placement).
        let builder = context.create_builder();
        builder.position_at_end(context.append_basic_block(f, "entry"));
        builder.build_return(None).expect("ret void");
        // Stamp nonnull on the SECOND parameter only.
        apply_param_attr(&context, f, AttrKind::Nonnull, 1);
        let ir = module.print_to_string().to_string();
        assert!(
            ir.contains("nonnull %1"),
            "nonnull must land on param 1; got:\n{ir}"
        );
        assert!(
            !ir.contains("nonnull %0"),
            "param 0 must carry no nonnull; got:\n{ir}"
        );
        module.verify().expect("module must verify");
    }

    #[test]
    fn test_apply_return_attr_appears_on_return_slot() {
        let context = Context::create();
        let module = context.create_module("t");
        let ctx = &context;
        let ptr = ctx.ptr_type(AddressSpace::default());
        let f = module.add_function("g", ptr.fn_type(&[], false), None);
        apply_return_attr(&context, f, AttrKind::Noalias);
        let ir = module.print_to_string().to_string();
        assert!(
            ir.contains("noalias"),
            "return noalias must attach; got:\n{ir}"
        );
        module.verify().expect("module must verify");
    }

    #[test]
    fn test_set_call_conv_sets_fastcc() {
        // LLVM `fastcc` numeric id is 8.
        const FASTCC: u32 = 8;
        let context = Context::create();
        let module = context.create_module("t");
        let f = two_ptr_fn(&module, "f");
        set_call_conv(f, FASTCC);
        assert_eq!(f.get_call_conventions(), FASTCC);
        let ir = module.print_to_string().to_string();
        assert!(ir.contains("fastcc"), "fastcc must appear; got:\n{ir}");
    }

    /// A `void(ptr)` DEFINITION (one param, a body) so param-position
    /// attributes print against a named `%0`.
    fn defined_one_ptr_fn<'ctx>(module: &Module<'ctx>, name: &str) -> FunctionValue<'ctx> {
        let ctx = module.get_context();
        let ptr = ctx.ptr_type(AddressSpace::default());
        let f = module.add_function(name, ctx.void_type().fn_type(&[ptr.into()], false), None);
        let builder = ctx.create_builder();
        builder.position_at_end(ctx.append_basic_block(f, "entry"));
        builder.build_return(None).expect("ret void");
        f
    }

    /// EVERY function-position [`AttrKind`] resolves to a non-zero LLVM kind id
    /// and round-trips into the printed IR. This is the standing proof the
    /// module docstring promises: a spelling that failed to resolve would
    /// attach `create_enum_attribute(0, …)` — nothing — and its text would be
    /// absent here. Each attr lands on its OWN function so no illegal
    /// combination (e.g. `noreturn` + `willreturn`) is ever formed.
    #[test]
    fn test_every_function_position_attr_kind_round_trips_in_ir() {
        let cases = [
            (AttrKind::Nounwind, "nounwind"),
            (AttrKind::Noreturn, "noreturn"),
            (AttrKind::Nofree, "nofree"),
            (AttrKind::Nosync, "nosync"),
            (AttrKind::Willreturn, "willreturn"),
            (AttrKind::Mustprogress, "mustprogress"),
            (AttrKind::Inlinehint, "inlinehint"),
            (AttrKind::Alwaysinline, "alwaysinline"),
            (AttrKind::Cold, "cold"),
        ];
        let context = Context::create();
        let module = context.create_module("t");
        for (i, (kind, spelling)) in cases.iter().enumerate() {
            let f = two_ptr_fn(&module, &format!("fn_attr_{i}"));
            apply_fn_attr(&context, f, *kind);
            let ir = f.print_to_string().to_string();
            assert!(
                ir.contains(spelling),
                "{spelling} must resolve and attach; got:\n{ir}"
            );
        }
    }

    /// EVERY parameter-position [`AttrKind`] resolves and round-trips on a
    /// pointer parameter — including `CapturesNone`, whose LLVM 21 spelling is
    /// `captures(none)` (the retired standalone `nocapture`). Each on its own
    /// function so `readonly` + `writeonly` never collide on one param.
    #[test]
    fn test_every_param_position_attr_kind_round_trips_in_ir() {
        let cases = [
            (AttrKind::Nonnull, "nonnull"),
            (AttrKind::Noundef, "noundef"),
            (AttrKind::Noalias, "noalias"),
            (AttrKind::ReadonlyParam, "readonly"),
            (AttrKind::WriteonlyParam, "writeonly"),
            (AttrKind::CapturesNone, "captures(none)"),
        ];
        let context = Context::create();
        let module = context.create_module("t");
        for (i, (kind, spelling)) in cases.iter().enumerate() {
            let f = defined_one_ptr_fn(&module, &format!("param_attr_{i}"));
            apply_param_attr(&context, f, *kind, 0);
            let ir = f.print_to_string().to_string();
            assert!(
                ir.contains(spelling),
                "{spelling} must resolve and attach on the param; got:\n{ir}"
            );
        }
    }

    /// `allocsize(elt)` — the single-argument `malloc` shape: `num_elts` packs
    /// to `0xFFFFFFFF` ("no count arg"), so only the element index prints.
    #[test]
    fn test_apply_fn_allocsize_malloc_shape_prints_single_index() {
        let context = Context::create();
        let module = context.create_module("t");
        let ptr = context.ptr_type(AddressSpace::default());
        let i64_ty = context.i64_type();
        let f = module.add_function("m", ptr.fn_type(&[i64_ty.into()], false), None);
        apply_fn_allocsize(&context, f, 0, None);
        let ir = module.print_to_string().to_string();
        assert!(
            ir.contains("allocsize(0)"),
            "malloc-shape allocsize prints one index; got:\n{ir}"
        );
        assert!(
            !ir.contains("allocsize(0, "),
            "no phantom second index; got:\n{ir}"
        );
    }

    /// `allocsize(elt, num)` — the two-argument `calloc` shape (`total =
    /// arg[num] * arg[elt]`). Locks the operand packing `(elt << 32) | num`
    /// by reading the printed indices back.
    #[test]
    fn test_apply_fn_allocsize_calloc_shape_prints_two_indices() {
        let context = Context::create();
        let module = context.create_module("t");
        let ptr = context.ptr_type(AddressSpace::default());
        let i64_ty = context.i64_type();
        let f = module.add_function(
            "c",
            ptr.fn_type(&[i64_ty.into(), i64_ty.into()], false),
            None,
        );
        apply_fn_allocsize(&context, f, 1, Some(0));
        let ir = module.print_to_string().to_string();
        assert!(
            ir.contains("allocsize(1,0)"),
            "calloc-shape allocsize prints (elt, num); got:\n{ir}"
        );
    }

    /// An arbitrary index pair round-trips exactly — a further guard that the
    /// `(elt << 32) | num` packing is not accidentally swapped or truncated.
    #[test]
    fn test_apply_fn_allocsize_arbitrary_indices_round_trip() {
        let context = Context::create();
        let module = context.create_module("t");
        let ptr = context.ptr_type(AddressSpace::default());
        let i64_ty = context.i64_type();
        let params = [i64_ty.into(); 6];
        let f = module.add_function("a", ptr.fn_type(&params, false), None);
        apply_fn_allocsize(&context, f, 3, Some(5));
        let ir = module.print_to_string().to_string();
        assert!(
            ir.contains("allocsize(3,5)"),
            "indices must round-trip as (3, 5); got:\n{ir}"
        );
    }

    /// `dereferenceable(n)` attaches on the requested parameter with its exact
    /// byte count.
    #[test]
    fn test_apply_param_dereferenceable_prints_exact_byte_count() {
        let context = Context::create();
        let module = context.create_module("t");
        let f = defined_one_ptr_fn(&module, "d");
        apply_param_dereferenceable(&context, f, 16, 0);
        let ir = module.print_to_string().to_string();
        assert!(
            ir.contains("dereferenceable(16)"),
            "dereferenceable(16) must attach; got:\n{ir}"
        );
    }

    /// `align(n)` attaches on the requested parameter with its exact alignment.
    #[test]
    fn test_apply_param_align_prints_exact_alignment() {
        let context = Context::create();
        let module = context.create_module("t");
        let f = defined_one_ptr_fn(&module, "al");
        apply_param_align(&context, f, 16, 0).expect("16 is a valid alignment");
        let ir = module.print_to_string().to_string();
        assert!(
            ir.contains("align 16"),
            "align 16 must attach on the param; got:\n{ir}"
        );
    }

    /// `align 0` is not a weaker alignment claim — LLVM has no encoding for
    /// it and rejects the module at `verify()`, an abort a whole compilation
    /// away from the site that computed the number. It must be refused here.
    #[test]
    fn test_apply_param_align_zero_is_a_shape_error() {
        let context = Context::create();
        let module = context.create_module("t");
        let f = defined_one_ptr_fn(&module, "al0");

        let r = apply_param_align(&context, f, 0, 0);

        assert!(
            matches!(r, Err(IrError::Shape { .. })),
            "align 0 must be refused, got {r:?}"
        );
        let ir = module.print_to_string().to_string();
        assert!(
            !ir.contains("align"),
            "a refused alignment must attach nothing; got:\n{ir}"
        );
    }

    /// A non-power-of-two alignment is equally unrepresentable: `align 3`
    /// passes any "is it non-zero" check and still fails the verifier.
    #[test]
    fn test_apply_param_align_non_power_of_two_is_a_shape_error() {
        let context = Context::create();
        let module = context.create_module("t");
        let f = defined_one_ptr_fn(&module, "al3");

        let r = apply_param_align(&context, f, 3, 0);

        assert!(
            matches!(r, Err(IrError::Shape { .. })),
            "align 3 must be refused, got {r:?}"
        );
    }

    /// The upper bound: LLVM stores an alignment as an exponent, so `2^32` is
    /// the largest expressible value and anything past it is out of domain
    /// even though it is a power of two.
    #[test]
    fn test_apply_param_align_above_llvm_maximum_is_a_shape_error() {
        let context = Context::create();
        let module = context.create_module("t");
        let f = defined_one_ptr_fn(&module, "alhuge");

        let ok = apply_param_align(&context, f, MAX_ALIGN, 0);
        let too_big = apply_param_align(&context, f, MAX_ALIGN * 2, 0);

        assert!(ok.is_ok(), "2^32 is the largest expressible alignment");
        assert!(
            matches!(too_big, Err(IrError::Shape { .. })),
            "an alignment past 2^32 must be refused, got {too_big:?}"
        );
    }

    /// The return-position enum attributes (`nonnull`, `noundef`) attach on the
    /// return slot of a pointer-returning function.
    #[test]
    fn test_apply_return_attr_nonnull_and_noundef_attach() {
        let context = Context::create();
        let module = context.create_module("t");
        let ptr = context.ptr_type(AddressSpace::default());
        let f = module.add_function("r", ptr.fn_type(&[], false), None);
        apply_return_attr(&context, f, AttrKind::Nonnull);
        apply_return_attr(&context, f, AttrKind::Noundef);
        let ir = module.print_to_string().to_string();
        assert!(ir.contains("nonnull"), "return nonnull; got:\n{ir}");
        assert!(ir.contains("noundef"), "return noundef; got:\n{ir}");
    }

    /// A call-site parameter attribute (`align`) attaches on the call operand,
    /// not the callee declaration — the shape the inline memcpy / memset
    /// lowerings rely on. `set_call_site_conv` likewise round-trips.
    #[test]
    fn test_call_site_param_align_and_conv_round_trip() {
        const FASTCC: u32 = 8;
        let context = Context::create();
        let module = context.create_module("t");
        let ptr = context.ptr_type(AddressSpace::default());
        let void = context.void_type();
        let callee = module.add_function("g", void.fn_type(&[ptr.into()], false), None);
        let caller = module.add_function("f", void.fn_type(&[ptr.into()], false), None);
        let builder = context.create_builder();
        builder.position_at_end(context.append_basic_block(caller, "entry"));
        let arg = caller
            .get_nth_param(0)
            .expect("caller has one param")
            .into_pointer_value();
        let site = builder
            .build_call(callee, &[arg.into()], "c")
            .expect("build call");
        apply_call_param_align(&context, site, 16, 0).expect("16 is a valid alignment");
        set_call_site_conv(site, FASTCC);
        builder.build_return(None).expect("ret void");
        assert_eq!(site.get_call_convention(), FASTCC, "call conv round-trips");
        let ir = module.print_to_string().to_string();
        assert!(
            ir.contains("align 16"),
            "call-site align 16 must attach on the operand; got:\n{ir}"
        );
    }

    /// The call-site form carries the same domain guard as the declaration
    /// form: an inline memcpy / memset lowering that computed a `0` or an odd
    /// alignment must be told at the site, not at `verify()`.
    #[test]
    fn test_apply_call_param_align_invalid_operand_is_a_shape_error() {
        let context = Context::create();
        let module = context.create_module("t");
        let ptr = context.ptr_type(AddressSpace::default());
        let void = context.void_type();
        let callee = module.add_function("g", void.fn_type(&[ptr.into()], false), None);
        let caller = module.add_function("f", void.fn_type(&[ptr.into()], false), None);
        let builder = context.create_builder();
        builder.position_at_end(context.append_basic_block(caller, "entry"));
        let arg = caller
            .get_nth_param(0)
            .expect("caller has one param")
            .into_pointer_value();
        let site = builder
            .build_call(callee, &[arg.into()], "c")
            .expect("build call");

        let zero = apply_call_param_align(&context, site, 0, 0);
        let odd = apply_call_param_align(&context, site, 12, 0);

        builder.build_return(None).expect("ret void");
        assert!(
            matches!(zero, Err(IrError::Shape { .. })),
            "call-site align 0 must be refused, got {zero:?}"
        );
        assert!(
            matches!(odd, Err(IrError::Shape { .. })),
            "call-site align 12 must be refused, got {odd:?}"
        );
        let ir = module.print_to_string().to_string();
        assert!(
            !ir.contains("align"),
            "a refused alignment must attach nothing; got:\n{ir}"
        );
    }

    /// A call-site enum parameter attribute (`nonnull`) attaches on the call
    /// operand via [`apply_call_param_attr`].
    #[test]
    fn test_apply_call_param_attr_enum_attaches_on_operand() {
        let context = Context::create();
        let module = context.create_module("t");
        let ptr = context.ptr_type(AddressSpace::default());
        let void = context.void_type();
        let callee = module.add_function("g", void.fn_type(&[ptr.into()], false), None);
        let caller = module.add_function("f", void.fn_type(&[ptr.into()], false), None);
        let builder = context.create_builder();
        builder.position_at_end(context.append_basic_block(caller, "entry"));
        let arg = caller
            .get_nth_param(0)
            .expect("caller has one param")
            .into_pointer_value();
        let site = builder
            .build_call(callee, &[arg.into()], "c")
            .expect("build call");
        apply_call_param_attr(&context, site, AttrKind::Nonnull, 0);
        builder.build_return(None).expect("ret void");
        let ir = module.print_to_string().to_string();
        assert!(
            ir.contains("nonnull"),
            "call-site nonnull must attach on the operand; got:\n{ir}"
        );
    }

    /// The `MemoryEffectSpec` packing is exact for every corner of the
    /// four-location / four-access grid (`argmem`=0, `inaccessible`=1,
    /// `errno`=2, `other`=3, each at bit `2*loc`) — the operand LLVM reads to
    /// derive `memory(…)`. A wrong shift here silently mis-summarises every
    /// runtime helper's memory effect (the `other`↔`errno` conflation this
    /// grid now pins was exactly such a bug).
    #[test]
    fn test_memory_effect_pack_covers_the_grid() {
        let pack = |a, i, e, o| {
            MemoryEffectSpec {
                argmem: a,
                inaccessible: i,
                errno: e,
                other: o,
            }
            .pack()
        };
        let n = Access::None;
        // Empty: touches nothing.
        assert_eq!(pack(n, n, n, n), 0);
        // Each location in isolation, read then write (access bits 1 and 2),
        // at bit 2*loc — argmem@0, inaccessible@2, errno@4, other@6.
        assert_eq!(pack(Access::Read, n, n, n), 1);
        assert_eq!(pack(Access::Write, n, n, n), 2);
        assert_eq!(pack(n, Access::Read, n, n), 1 << 2);
        assert_eq!(pack(n, Access::Write, n, n), 2 << 2);
        assert_eq!(pack(n, n, Access::Read, n), 1 << 4);
        assert_eq!(pack(n, n, Access::Write, n), 2 << 4);
        assert_eq!(pack(n, n, n, Access::Read), 1 << 6);
        assert_eq!(pack(n, n, n, Access::Write), 2 << 6);
        // ReadWrite everywhere: 3 | (3<<2) | (3<<4) | (3<<6) = 255 (all ones).
        let rw = Access::ReadWrite;
        assert_eq!(pack(rw, rw, rw, rw), 255);
        // The registrar shape (argmem+inaccessible read-write, errno/other none).
        assert_eq!(pack(rw, rw, n, n), 15);
        // `other` (globals) must NOT collide with `errno`: an other-only Read
        // (64) and an errno-only Read (16) are distinct — the bug that let a
        // ReadOnly callee under-claim globals.
        assert_ne!(pack(n, n, n, Access::Read), pack(n, n, Access::Read, n));
    }

    /// The `memory(…)` operand preserves the per-location access axis into the
    /// printed IR: a whole-memory read spec (all four locations, INCLUDING
    /// `other`/globals) collapses to LLVM's `memory(read)`, while an
    /// argmem-only read lists only `argmem` — the two are distinguishable, and
    /// crucially the whole-memory read is NOT mis-encoded as
    /// `memory(argmem: read, inaccessiblemem: read, errnomem: read)` (globals
    /// none) — the `other`→`errnomem` conflation bug this locks against.
    #[test]
    fn test_apply_fn_memory_effect_preserves_the_location_axis() {
        let context = Context::create();
        let module = context.create_module("t");
        let f_all = two_ptr_fn(&module, "all");
        apply_fn_memory_effect(
            &context,
            f_all,
            MemoryEffectSpec {
                argmem: Access::Read,
                inaccessible: Access::Read,
                errno: Access::Read,
                other: Access::Read,
            },
        );
        let all_ir = f_all.print_to_string().to_string();
        // All four locations read → LLVM's whole-memory `memory(read)`, which
        // DOES cover globals. The buggy 3-slot pack printed
        // `memory(argmem: read, inaccessiblemem: read, errnomem: read)` (globals
        // omitted = none) — assert we do NOT emit that shape.
        assert!(
            all_ir.contains("memory(read)"),
            "whole-memory read must collapse to memory(read) (globals covered); got:\n{all_ir}"
        );
        assert!(
            !all_ir.contains("errnomem: read"),
            "whole-memory read must not degrade to a per-location list omitting globals; \
             got:\n{all_ir}"
        );
        let f_arg = two_ptr_fn(&module, "arg");
        apply_fn_memory_effect(
            &context,
            f_arg,
            MemoryEffectSpec {
                argmem: Access::Read,
                inaccessible: Access::None,
                errno: Access::None,
                other: Access::None,
            },
        );
        let arg_ir = f_arg.print_to_string().to_string();
        assert!(
            arg_ir.contains("memory(argmem: read)"),
            "argmem-only read lists only argmem; got:\n{arg_ir}"
        );
        assert!(
            !arg_ir.contains("inaccessiblemem: read"),
            "argmem-only must not claim inaccessible read; got:\n{arg_ir}"
        );
    }
}
