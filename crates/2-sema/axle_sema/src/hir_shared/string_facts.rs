//! Shared owned-`String` producer predicate — the one place that answers
//! "does a call hand back a freshly-owned `String` buffer?".
//!
//! Two passes ask it: `returns_owned_string` (to classify a user function
//! as ownership-transferring) and `ffi_string_ownership` (to flag a
//! `let s = call()` local for its scope-exit free). If they diverge —
//! e.g. one resolving only `Function` targets while the other also
//! resolves `Method` targets — a `return I64::toString(n)` (a
//! static-method call) is seen as owning by one and not the other,
//! leaking every caller's binding. Resolving through the shared
//! [`OwnershipFacts`] keeps them in lock-step.

use crate::hir_shared::ownership_facts::OwnershipFacts;
use axle_hir::{HirCallTarget, HirProgram, HirType};
use std::collections::HashSet;

/// The `FunctionId.0`s of the native shims that hand back a malloc-backed
/// owned `AxleString` — `is_native` functions whose declared return type
/// is `String`. Both `ffi_string_ownership` and `returns_owned_string`
/// read this one build; a divergence (e.g. one gaining a `link_name`
/// gate) would leak or double-free every native-string binding.
///
/// `is_native` alone is not the fact. It means "no body **here**", which covers
/// both a real `#[axle_native]` shim and a stdlib method whose Axle body was
/// compiled into `stdlib.bc`. The malloc contract belongs to the first only, so
/// the second is excluded via
/// [`HirProgram::stdlib_opaque_string_returns`] — which is where the reason,
/// and which way the exclusion errs, is written down.
pub(crate) fn native_string_fns(program: &HirProgram) -> HashSet<u32> {
    program
        .functions
        .iter()
        .filter(|f| {
            f.is_native
                && matches!(f.return_type, HirType::String)
                && !program.stdlib_opaque_string_returns.contains(&f.id)
        })
        .map(|f| f.id.0)
        .collect()
}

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
