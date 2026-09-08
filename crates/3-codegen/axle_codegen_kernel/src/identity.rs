//! The identity of an LLVM value or type, as a cache key.
//!
//! A per-block cache keyed on "the same GEP", "the same pair of operands" or
//! "the same struct type" needs a key that is *identity*, not structure: two
//! `getelementptr` instructions with equal operands are still two
//! instructions, and folding them into one cache slot would hand a caller the
//! value computed for the other.
//!
//! LLVM already has that identity — the address of the `Value` or `Type` it
//! interns — and inkwell exposes it through `AsValueRef` / `AsTypeRef`. Taking
//! it at the call site means every cache in the back end imports a raw handle
//! trait to write one cast, which is how ten sites came to spell the same
//! thing beside a helper that already answered it.
//!
//! # What a key is, and is not
//!
//! It is stable for as long as the module is alive, and unique among live
//! values — which is all a cache that is cleared per block or per function
//! needs. It is **not** a name, not stable across runs, and not meaningful
//! once the module is dropped: LLVM reuses the storage, so a key outliving its
//! value can collide with an unrelated one. A cache holding keys past the
//! module's life is the one misuse this module cannot prevent, and the reason
//! the caches here are all scope-bound.

use inkwell::types::AsTypeRef;
use inkwell::values::AsValueRef;

/// The SSA identity of `value`.
///
/// Any inkwell value answers it — a `PointerValue` from a GEP, the two
/// `IntValue` operands of an arithmetic node — so a cache keyed on one, on a
/// pair, or on a value-and-type tuple reads the same way.
pub fn ssa_key(value: impl AsValueRef) -> u64 {
    value.as_value_ref() as u64
}

/// The identity of `ty`, for a cache whose key includes the type a GEP walks.
///
/// Separate from [`ssa_key`] because LLVM interns types and values in
/// different tables: the two spaces are unrelated, and a key mixing them
/// without saying which is which would be a collision nobody could read.
pub fn type_key(ty: impl AsTypeRef) -> u64 {
    ty.as_type_ref() as u64
}

/// Whether two values are the *same* SSA value.
///
/// The question `a == b` cannot answer for every inkwell value type, and the
/// ones where it can compare structurally rather than by identity — which is a
/// different question, and the wrong one when the caller is asking whether an
/// idiom's two operands are literally the same definition.
pub fn same_ssa(a: impl AsValueRef, b: impl AsValueRef) -> bool {
    ssa_key(a) == ssa_key(b)
}
