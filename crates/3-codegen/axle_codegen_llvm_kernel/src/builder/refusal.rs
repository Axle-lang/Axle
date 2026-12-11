//! The fixed words of the builder doors: the refusals each wording once.
//!
//! Entry: none; constants only. Exit: a refusal's text is one string here, so
//! the door that raises it and the test that reads it cannot drift.

/// The aligned-load door's refusal that the emitted load folded to a value, so
/// there is no instruction to state the alignment on.
pub(super) const ALIGNED_LOAD_NOT_AN_INSTRUCTION: &str =
    "load_aligned_to: the load folded to a value, not an instruction";
/// The aligned-load door's instruction refused the alignment it was given.
pub(super) const ALIGNED_LOAD_ALIGNMENT_REFUSED: &str =
    "load_aligned_to: the emitted instruction refused an alignment";
/// [`ALIGNED_LOAD_ALIGNMENT_REFUSED`]'s mirror for a store.
pub(super) const ALIGNED_STORE_ALIGNMENT_REFUSED: &str =
    "store_aligned_to: the emitted instruction refused an alignment";

/// [`ALIGNED_LOAD_NOT_AN_INSTRUCTION`]'s twin for the unaligned door, worded
/// for the door that states no alignment of its own.
pub(super) const UNALIGNED_LOAD_NOT_AN_INSTRUCTION: &str =
    "load_unaligned: the load folded to a value, not an instruction";
/// [`ALIGNED_LOAD_ALIGNMENT_REFUSED`]'s twin for the unaligned door.
pub(super) const UNALIGNED_LOAD_ALIGNMENT_REFUSED: &str =
    "load_unaligned: the emitted instruction refused an alignment";
/// [`UNALIGNED_LOAD_ALIGNMENT_REFUSED`]'s mirror for a store.
pub(super) const UNALIGNED_STORE_ALIGNMENT_REFUSED: &str =
    "store_unaligned: the emitted instruction refused an alignment";

/// A function declared with no body has no entry block to anchor an
/// allocation or a hoisted call at.
pub(crate) const NO_ENTRY_BLOCK: &str = "the function has no entry block";

/// The refusal each terminator-emitting op returns when the current block
/// already has a terminator. One `&'static str` per op, so the op name cannot be
/// composed at the site.
pub(crate) const TERMINATED_BR: &str = "br on an already-terminated block";
/// See [`TERMINATED_BR`].
pub(crate) const TERMINATED_COND_BR: &str = "cond_br on an already-terminated block";
/// See [`TERMINATED_BR`].
pub(crate) const TERMINATED_UNREACHABLE: &str = "unreachable on an already-terminated block";
/// See [`TERMINATED_BR`].
pub(crate) const TERMINATED_RET: &str = "ret on an already-terminated block";
/// See [`TERMINATED_BR`].
pub(crate) const TERMINATED_SWITCH: &str = "switch on an already-terminated block";
/// See [`TERMINATED_BR`]. Shared by the whole `getelementptr` family, whose
/// members are one op to a reader of the refusal.
pub(crate) const TERMINATED_GEP: &str = "gep on an already-terminated block";
/// See [`TERMINATED_BR`]. The catch-all the two emission doors return for every
/// op that does not name itself above — a store, a load, a call. Not a second
/// terminator, but an instruction inkwell appends *after* one, which is equally
/// invalid and equally invisible until `verify()`.
pub(crate) const TERMINATED_INSTRUCTION: &str = "instruction on an already-terminated block";

/// The three ways a φ-node is malformed, worded once for both φ builders: the
/// one-shot `phi` and the two-phase `PhiSeal`. Each is invalid IR that still
/// links, so each is a returned error in every build profile.
pub(crate) const PHI_EMPTY: &str =
    "phi: a φ-node needs at least one incoming edge (an empty φ is invalid IR)";
/// See [`PHI_EMPTY`].
pub(crate) const PHI_TYPE_MISMATCH: &str = "phi: an incoming value's type differs from the φ type";
/// See [`PHI_EMPTY`]. LLVM rejects a φ that names one predecessor twice with
/// two different values, so the pair is refused here rather than at a
/// downstream `verify()`.
pub(crate) const PHI_DUPLICATE_PRED: &str =
    "phi: two incoming edges from the same predecessor block carry different values";

/// The value is not an integer, so it has no range to assume.
pub(super) const NOT_AN_INTEGER: &str = "assume_int_in_range: the value is not an integer";
/// A bound is not a value of the integer's width in the stated reading.
pub(super) const BOUND_OUTSIDE_WINDOW: &str =
    "assume_int_in_range: a bound is not a value of the integer's width and reading";
/// The lower bound exceeds the upper one: the range is empty.
pub(super) const EMPTY_RANGE: &str = "assume_int_in_range: the lower bound exceeds the upper bound";

/// `set_atomic_ordering` refused the ordering for the kind of access: a release
/// or acquire-release load, or an acquire or acquire-release store.
pub(super) const ORDERING_REFUSED_FOR_ACCESS: &str =
    "an atomic load cannot release and an atomic store cannot acquire";

/// A fence was asked to order nothing.
pub(super) const FENCE_ORDERING_REFUSED: &str =
    "a fence must acquire, release, acquire-release or be sequentially consistent";

/// The value a load door just emitted is not an instruction the ordering can be
/// set on.
pub(super) const ACCESS_NOT_AN_INSTRUCTION: &str = "an atomic access is emitted as an instruction";
