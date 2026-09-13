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
//! [`SsaId`] and [`LlvmTypeId`] are types rather than a bare `u64` because a
//! GEP key holds three of them at once — a base pointer, an index, an element
//! type — and transposing two compiles, returning the address computed for a
//! different GEP. The third comes from LLVM's *type* table while the first two
//! come from its value table, two unrelated spaces whose numbers can collide
//! with nothing in a `u64` to say which is which. Neither type hands its number
//! back: comparing and hashing are all a cache does with it.
//!
//! An identity is stable while the module lives, and unique among live values —
//! which is all a cache cleared per block or per function needs. It is **not** a
//! name, not stable across runs, and meaningless once the module is dropped:
//! LLVM reuses the storage, so an id outliving its value can collide with an
//! unrelated one. A cache holding ids past the module's life is the one misuse
//! this module cannot prevent, and the reason the caches that use it are all
//! scope-bound.

use inkwell::types::AsTypeRef;
use inkwell::values::AsValueRef;

use crate::builder::sealed::Wraps;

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

/// `value.ssa_id()`, on every value of the vocabulary.
///
/// A method rather than a function taking one: the identity is a property *of*
/// the value and reads that way at a call site, and a free `ssa_id(x)` would be
/// typed to whichever value its first caller held.
pub trait SsaIdentity {
    /// This value's identity.
    fn ssa_id(&self) -> SsaId;
}

impl<'ctx, T: Wraps<'ctx>> SsaIdentity for T
where
    T::Llvm: AsValueRef,
{
    fn ssa_id(&self) -> SsaId {
        SsaId((*self).llvm().as_value_ref() as u64)
    }
}

/// `ty.llvm_type_id()`, on every representation. See [`SsaIdentity`].
pub trait LlvmTypeIdentity {
    /// This type's identity.
    fn llvm_type_id(&self) -> LlvmTypeId;
}

impl<'ctx, T: Wraps<'ctx>> LlvmTypeIdentity for T
where
    T::Llvm: AsTypeRef,
{
    fn llvm_type_id(&self) -> LlvmTypeId {
        LlvmTypeId((*self).llvm().as_type_ref() as u64)
    }
}
