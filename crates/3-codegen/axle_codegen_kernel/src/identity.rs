//! `value.ssa_id()` — the identity of an LLVM value or type, as a typed key.
//!
//! A per-block CSE cache keyed on "the same GEP", "the same pair of operands"
//! or "the same struct type" needs *identity*, not structure: two
//! `getelementptr` instructions with equal operands are still two
//! instructions, and folding them into one slot hands a caller the value
//! computed for the other.
//!
//! LLVM already has that identity — the address it interns the `Value` or
//! `Type` at — and inkwell exposes it through `AsValueRef` / `AsTypeRef`.
//!
//! # Why the identity is a type and not a `u64`
//!
//! It came back as a bare `u64` and the caches keyed on that, which put three
//! of them side by side in one struct: a base pointer, an index, and an
//! element type. Transposing the first two compiles and returns the address
//! computed for a different GEP. Worse, the first two come from LLVM's value
//! table and the third from its type table — two unrelated spaces whose
//! numbers can collide, with nothing in the key to say which is which.
//!
//! [`SsaId`] and [`LlvmTypeId`] are separate types for that reason, and
//! neither hands its number back: there is nothing to do with the number that
//! is not comparing or hashing it, both of which the type does.
//!
//! # What an identity is, and is not
//!
//! Stable while the module lives, and unique among live values — which is all
//! a cache cleared per block or per function needs. It is **not** a name, not
//! stable across runs, and meaningless once the module is dropped: LLVM reuses
//! the storage, so an id outliving its value can collide with an unrelated
//! one. A cache holding ids past the module's life is the one misuse this
//! module cannot prevent, and the reason the caches that use it are all
//! scope-bound.

use inkwell::types::AsTypeRef;
use inkwell::values::AsValueRef;

/// The identity of an LLVM value — what a CSE cache is keyed on.
///
/// Ordered as well as hashed so a keyed collection can be a sorted map, and
/// so a debug dump of one is stable between runs of the same build.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SsaId(u64);

/// The identity of an LLVM type.
///
/// A separate type from [`SsaId`], not a newtype habit: LLVM interns types and
/// values in different tables, so the two numbers are unrelated and a key that
/// mixed them without saying which is which would collide where nobody could
/// read it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct LlvmTypeId(u64);

/// `value.ssa_id()`, on every inkwell value.
///
/// A method rather than a function taking one, because the identity is a
/// property *of* the value and reads that way at a call site — and because
/// spelling it `ssa_id(x)` invites a helper typed to whichever value the first
/// caller had, which is how the previous one ended up taking a `PointerValue`
/// while half its callers held an `IntValue`.
pub trait SsaIdentity {
    /// This value's identity.
    fn ssa_id(&self) -> SsaId;
}

impl<T: AsValueRef> SsaIdentity for T {
    fn ssa_id(&self) -> SsaId {
        SsaId(self.as_value_ref() as u64)
    }
}

/// `ty.llvm_type_id()`, on every inkwell type. See [`SsaIdentity`].
pub trait LlvmTypeIdentity {
    /// This type's identity.
    fn llvm_type_id(&self) -> LlvmTypeId;
}

impl<T: AsTypeRef> LlvmTypeIdentity for T {
    fn llvm_type_id(&self) -> LlvmTypeId {
        LlvmTypeId(self.as_type_ref() as u64)
    }
}
