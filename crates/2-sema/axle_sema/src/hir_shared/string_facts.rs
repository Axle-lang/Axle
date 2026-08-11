//! Shared owned-`String` producer predicate — the one place that answers
//! "does a call hand back a freshly-owned `String` buffer?".
//!
//! Three passes ask it: `returns_owned_string` (to classify a user function
//! as ownership-transferring), `ffi_string_ownership` (to flag a
//! `let s = call()` local for its scope-exit free), and
//! `hir_passes::container_acquire` (to decide whether an element argument's
//! buffer can be handed to a container bare). If they diverge —
//! e.g. one resolving only `Function` targets while the other also
//! resolves `Method` targets — a `return I64::toString(n)` (a
//! static-method call) is seen as owning by one and not the other,
//! leaking every caller's binding. Resolving through the shared
//! [`OwnershipFacts`] keeps them in lock-step.
//!
//! # Why the *set* is a type and not a `filter` each caller writes
//!
//! The predicate is two id sets read together, and a consumer that rebuilds
//! them inline gets one of them subtly wrong. `container_acquire` did exactly
//! that — `f.is_native && return_type == String`, without the
//! [`HirProgram::stdlib_opaque_string_returns`] exclusion — so
//! `m.put(e.getMessage(), v)` handed the container the **exception's own
//! `message` field**, which both then freed. The failure is a heap corruption
//! and no test in the corpus sees it, because the divergence is invisible at
//! every site except the one that matters. So the pair is built once, by
//! [`OwnedStringProducers::build`], and there is no loose `filter` left to copy.

use crate::hir_shared::ownership_facts::OwnershipFacts;
use axle_hir::{HirCallTarget, HirProgram, HirType};
use std::collections::HashSet;

/// The two id sets that together answer "does this call hand back a fresh
/// owned `String` buffer?", built once and read together.
///
/// Held as one value rather than two loose `HashSet`s because they are only
/// ever meaningful as a pair: a consumer that has one and re-derives the other
/// re-opens the divergence this module exists to close (see the module doc).
pub(crate) struct OwnedStringProducers {
    /// Native shims whose `String` return is a fresh malloc'd buffer.
    native: HashSet<u32>,
    /// Functions `returns_owned_string` proved transfer their result.
    owned_returning: HashSet<u32>,
}

impl OwnedStringProducers {
    /// Snapshot both halves from `program`.
    pub(crate) fn build(program: &HirProgram) -> Self {
        Self {
            native: native_string_fns(program),
            owned_returning: program
                .functions
                .iter()
                .filter(|f| f.returns_owned_string)
                .map(|f| f.id.0)
                .collect(),
        }
    }

    /// `true` when `target`'s resolved callee hands back a fresh owned buffer.
    pub(crate) fn call_returns_owned(
        &self,
        target: &HirCallTarget,
        facts: &OwnershipFacts,
    ) -> bool {
        call_returns_owned_string(target, &self.native, &self.owned_returning, facts)
    }
}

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

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{FunctionId, HirBlock, HirFunction};

    /// A synthesised stdlib method: bodiless (`is_native`) and declared to
    /// return `String`, exactly like a real `#[axle_native]` shim.
    fn stdlib_string_method(id: u32, name: &str) -> HirFunction {
        HirFunction {
            id: FunctionId::new(id),
            name: name.into(),
            return_type: HirType::String,
            effective_return_type: HirType::String,
            is_native: true,
            body: HirBlock::new(Vec::new(), Span::dummy()),
            ..Default::default()
        }
    }

    /// A shim's `String` return really is a fresh buffer — the inference the
    /// exclusion below must not break.
    #[test]
    fn test_owned_string_producers_native_shim_is_a_producer() {
        let mut p = HirProgram::new();
        p.push_function(stdlib_string_method(0, "Text.repeat"));
        assert!(produces_owned(&p, 0));
    }

    /// …and a stdlib method whose Axle body returns a field of its receiver is
    /// **not**, however it is spelled. `is_native` means "no body here", which
    /// is true of `Exception::getMessage` too; treating its result as owned
    /// makes the caller free the exception's own `message`.
    ///
    /// Asserted on [`OwnedStringProducers`] rather than on the free function,
    /// because the bug this pins was a consumer building the set itself: any
    /// future consumer that goes through the type inherits the exclusion, and
    /// there is no other way in.
    #[test]
    fn test_owned_string_producers_opaque_stdlib_return_is_not_a_producer() {
        let mut p = HirProgram::new();
        p.push_function(stdlib_string_method(0, "Exception.getMessage"));
        p.stdlib_opaque_string_returns.insert(FunctionId::new(0));
        assert!(
            !produces_owned(&p, 0),
            "a stdlib method reported as returning a receiver field must not be \
             classified as an owned-buffer producer — a container handed its \
             result bare frees a buffer the receiver still owns"
        );
    }

    /// Ask through the real entry point, so what is pinned is the answer every
    /// consumer gets rather than an internal set a future consumer could
    /// bypass by rebuilding it.
    fn produces_owned(p: &HirProgram, fid: u32) -> bool {
        OwnedStringProducers::build(p).call_returns_owned(
            &HirCallTarget::Function(FunctionId::new(fid)),
            &OwnershipFacts::build(p),
        )
    }
}
