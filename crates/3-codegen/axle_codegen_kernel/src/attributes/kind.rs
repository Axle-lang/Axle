//! The closed set of LLVM attribute spellings, and the two constructors that
//! turn one into an inkwell `Attribute`.
//!
//! **Why a closed enum, not a `&str` name + kind-id lookup.** Inkwell resolves
//! an enum attribute through `Attribute::get_named_enum_kind_id`, which returns
//! id `0` for a spelling the linked LLVM build does not know — a typo, or an
//! attribute renamed across LLVM versions. Driving that lookup off a free
//! `&str` meant an unknown spelling produced a `create_enum_attribute(0, …)`
//! that silently attached nothing in release (the guarding `debug_assert!`
//! fired only in debug), stripping the optimisation hint with no diagnostic.
//! [`AttrKind`] closes the set to spellings LLVM 21 is guaranteed to expose, so
//! every kind id resolves non-zero and there is no silent-no-op branch to hide
//! behind.

use inkwell::attributes::Attribute;
use inkwell::context::Context;

/// LLVM spelling of the integer-valued `allocsize` function attribute.
pub(super) const SPELL_ALLOCSIZE: &str = "allocsize";
/// LLVM spelling of the typed `memory(…)` function attribute.
pub(super) const SPELL_MEMORY: &str = "memory";
/// LLVM spelling of the integer-valued `dereferenceable` param attribute.
pub(super) const SPELL_DEREFERENCEABLE: &str = "dereferenceable";
/// LLVM spelling of the allocator form: `n` live bytes, or null.
pub(super) const SPELL_DEREFERENCEABLE_OR_NULL: &str = "dereferenceable_or_null";
/// LLVM spelling of the integer-valued `align` param attribute.
pub(super) const SPELL_ALIGN: &str = "align";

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
    /// `uwtable` — the function carries an unwind table, so a stack walk can
    /// step through its frame: what a crash dump needs to name the calls that
    /// led there, and what a C++ exception crossing an `extern "C"` boundary
    /// needs to unwind through an Axle frame. Stamped on every definition.
    Uwtable,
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
            AttrKind::Uwtable => "uwtable",
        }
    }
}

/// The LLVM kind id `kind` resolves to — the same lookup
/// [`enum_attr`] builds the attribute from, exposed on its own because
/// removing an attribute needs the id and not a fresh `Attribute`.
pub(crate) fn enum_kind_id(kind: AttrKind) -> u32 {
    Attribute::get_named_enum_kind_id(kind.spelling())
}

/// Build the zero-payload enum attribute for `kind` in `context`. The
/// kind id resolves non-zero for every [`AttrKind`] variant on the pinned
/// LLVM build, so no fallible / no-op branch exists.
pub(crate) fn enum_attr(context: &Context, kind: AttrKind) -> Attribute {
    context.create_enum_attribute(enum_kind_id(kind), 0)
}

/// Build an integer-valued enum attribute (`spelling(value)`), used by the
/// operand-carrying attributes whose spellings live outside [`AttrKind`].
pub(super) fn valued_attr(context: &Context, spelling: &str, value: u64) -> Attribute {
    let id = Attribute::get_named_enum_kind_id(spelling);
    context.create_enum_attribute(id, value)
}
