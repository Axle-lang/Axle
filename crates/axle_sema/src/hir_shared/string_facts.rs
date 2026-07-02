//! Shared owned-`String` producer predicate — the one place that answers
//! "does a call hand back a freshly-owned `String` buffer?".
//!
//! Two passes ask it: `returns_owned_string` (to classify a user function
//! as ownership-transferring) and `ffi_string_ownership` (to flag a
//! `let s = call()` local for its scope-exit free). They had diverged —
//! one resolved only `Function` targets, the other also `Method` targets
//! — so a `return I64::toString(n)` (a static-method call) was seen as
//! owning by one and not the other, leaking every caller's binding.
//! Resolving through the shared [`OwnershipFacts`] keeps them in lock-step.

use crate::hir_shared::ownership_facts::OwnershipFacts;
use axle_hir::HirCallTarget;
use std::collections::HashSet;

/// `true` when the call's resolved callee returns a fresh owned `String`
/// buffer — a native `String` shim (`native_string_fns`) or a function /
/// method proven to transfer ownership of its result (`owned_returning`).
///
/// Resolution is the shared [`OwnershipFacts::resolve`], so a free
/// function and a static method are treated identically; a target with no
/// static signature (builtin / lambda / import / constructor) is not an
/// owned-string producer here.
pub(crate) fn call_returns_owned_string(
    target: &HirCallTarget,
    native_string_fns: &HashSet<u32>,
    owned_returning: &HashSet<u32>,
    facts: &OwnershipFacts,
) -> bool {
    match facts.resolve(target) {
        Some(fid) => native_string_fns.contains(&fid) || owned_returning.contains(&fid),
        None => false,
    }
}
