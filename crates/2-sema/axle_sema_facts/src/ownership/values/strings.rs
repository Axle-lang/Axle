//! Shared owned-`String` producer predicate — the one place that answers
//! "does a call hand back a freshly-owned `String` buffer?".
//!
//! Three passes ask it: `returns_owned_string` (to classify a user function
//! as ownership-transferring), `ffi_string_ownership` (to flag a
//! `let s = call()` local for its scope-exit free), and
//! `hir_passes::string_acquire` (to decide whether an element argument's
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
//! them inline gets one of them subtly wrong: a rebuild that drops the
//! [`HirProgram::stdlib_opaque_returns`] exclusion — spelling the native half
//! `f.is_native && return_type == String` — reads `m.put(e.getMessage(), v)` as
//! handing the container the **exception's own `message` field**, which both
//! then free. The failure is a heap corruption and no test in the corpus sees
//! it, because the divergence is invisible at every site except the one that
//! matters. So the pair is built once, by [`OwnedStringProducers::build`], and
//! there is no loose `filter` left to copy.

use std::collections::HashSet;

use axle_hir_core::ids::FunctionId;
use axle_hir_core::ty::HirType;

use axle_hir::expr::HirCallTarget;
use axle_hir::program::{DeclaredNativeResult, HirProgram};

use crate::ownership::retention::OwnershipFacts;

/// The two id sets that together answer "does this call hand back a fresh
/// owned `String` buffer?", built once and read together.
///
/// Held as one value rather than two loose `HashSet`s because they are only
/// ever meaningful as a pair: a consumer that has one and re-derives the other
/// re-opens the divergence this module exists to close (see the module doc).
pub struct OwnedStringProducers {
    /// Native shims whose `String` return is a fresh malloc'd buffer.
    native: HashSet<FunctionId>,
    /// Functions `returns_owned_string` proved transfer their result.
    owned_returning: HashSet<FunctionId>,
}

impl OwnedStringProducers {
    /// Snapshot both halves from `program`.
    pub fn build(program: &HirProgram) -> Self {
        Self {
            native: native_string_fns(program),
            owned_returning: program
                .functions
                .iter()
                .filter(|f| f.returns_owned_string)
                .map(|f| f.id)
                .collect(),
        }
    }

    /// The pair, borrowed.
    pub fn proven(&self) -> ProvenStrings<'_> {
        ProvenStrings {
            native: &self.native,
            owned_returning: &self.owned_returning,
        }
    }

    /// [`ProvenStrings::call_returns_owned`] over this pair.
    pub fn call_returns_owned(&self, target: &HirCallTarget, facts: &OwnershipFacts) -> bool {
        self.proven().call_returns_owned(target, facts)
    }
}

/// The two halves of [`OwnedStringProducers`], borrowed: what the fixpoint that
/// is still proving the second half reads.
#[derive(Clone, Copy)]
pub struct ProvenStrings<'a> {
    /// The native shims, from [`native_string_fns`].
    pub native: &'a HashSet<FunctionId>,
    /// The functions proven, so far, to transfer their result.
    pub owned_returning: &'a HashSet<FunctionId>,
}

impl ProvenStrings<'_> {
    /// `true` when the call's resolved callee hands back a fresh owned `string`,
    /// at once or once awaited: a native shim, a function or method proven to
    /// transfer its result, or `__string_clone`, which allocates a fresh buffer
    /// by construction.
    ///
    /// Resolution is the shared [`OwnershipFacts::resolve`], so a free function
    /// and a static method are treated identically. A trait call answers for every
    /// body it may run. A target with no static signature is otherwise not a
    /// producer; the clone is the one builtin that is, because its result shares
    /// nothing with its argument.
    pub fn call_returns_owned(self, target: &HirCallTarget, facts: &OwnershipFacts) -> bool {
        if target.is_string_clone() {
            return true;
        }
        match facts.bodies_of_a_trait_call(target) {
            Some(bodies) => !bodies.is_empty() && bodies.into_iter().all(|body| self.mints(body)),
            None => facts.resolve(target).is_some_and(|body| self.mints(body)),
        }
    }

    /// `true` when `function` hands back a fresh owned `string`.
    fn mints(self, function: FunctionId) -> bool {
        self.native.contains(&function) || self.owned_returning.contains(&function)
    }
}

/// The native shims that hand back a malloc-backed
/// owned `AxleString` — `is_native` functions declared to return a `string`, or
/// a `Future` of one, whose text the awaiter receives. Both `ffi_string_ownership` and `returns_owned_string`
/// read this one build; a divergence (e.g. one gaining a `link_symbol`
/// gate) would leak or double-free every native-string binding.
///
/// `is_native` alone is not the fact. It means "no body **here**", which covers
/// both a real `#[axle_native]` shim and a stdlib method whose Axle body was
/// compiled into `stdlib.bc`. The malloc contract belongs to the first only, so
/// the second is excluded via
/// [`HirProgram::stdlib_opaque_returns`] — which is where the reason,
/// and which way the exclusion errs, is written down — and so is a function
/// handing one of its arguments back whole
/// ([`HirProgram::stdlib_returned_arguments`]): its result is the caller's own
/// buffer, which a fresh reading would free under it.
pub fn native_string_fns(program: &HirProgram) -> HashSet<FunctionId> {
    program
        .functions
        .iter()
        .filter(|f| {
            f.is_native
                && matches!(f.return_type.awaited_value(), HirType::String)
                && program.declared_native_result(f.id) == DeclaredNativeResult::Minted
        })
        .map(|f| f.id)
        .collect()
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::FunctionId;

    use axle_hir::program::HirFunction;
    use axle_hir::stmt::HirBlock;

    use super::*;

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
        p.stdlib_opaque_returns.insert(FunctionId::new(0));
        assert!(
            !produces_owned(&p, 0),
            "a stdlib method reported as returning a receiver field must not be \
             classified as an owned-buffer producer — a container handed its \
             result bare frees a buffer the receiver still owns"
        );
    }

    /// The text a `Future<string>` shim settles is minted like the one its
    /// blocking twin returns, so the awaiter owes its release.
    #[test]
    fn test_owned_string_producers_native_future_of_a_string_is_a_producer() {
        let mut p = HirProgram::new();
        let mut twin = stdlib_string_method(0, "__pollDnsResolve");
        twin.return_type = HirType::Future(Box::new(HirType::String));
        p.push_function(twin);
        assert!(produces_owned(&p, 0));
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
