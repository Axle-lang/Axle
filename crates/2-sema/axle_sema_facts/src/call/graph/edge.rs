//! What one call site reaches — the vocabulary every interprocedural pass
//! reads instead of resolving the target itself.
//!
//! Wider than "an id or nothing" on purpose. The passes disagree about what an
//! unresolved site means, and each disagreement is a safety decision with a
//! direction: an unknown callee *may throw* for `may_throw` and *may free* for
//! `nofree`, and `param::store_away` has no safe answer at all. So the variants
//! name **why** a site did not resolve and the consumer decides. Collapsing
//! them to `Option<FunctionId>` would hand one pass's direction to all of them.

use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::positions::TraitMethodIndex;

/// One call site's target, classified: two variants carrying the body that
/// runs, four carrying why the resolution missed, and the intrinsic that has
/// no body to resolve.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallEdge {
    /// A `Function` target, or a `Method` the class's positional method
    /// table indexes. The named body is what runs.
    Body(FunctionId),
    /// A constructor body: an explicit `Constructor(T)` target, or the
    /// implicit ctor edge of a `new T(...)` allocation node.
    Ctor(FunctionId),
    /// A `Function` / `Method` target the positional resolver could not
    /// index — post-lowering this means the method table and the type
    /// checker disagree about the class.
    UnresolvedBody,
    /// A constructor edge whose class has no ctor registered under
    /// [`axle_hir_core::naming::ctor_of`].
    ///
    /// `stdlib_handle` is the one distinction that matters here and it is
    /// reported, not judged: a stdlib handle class (`HashMap`, `File`, …)
    /// has its ctor registered as the synthesised FFI `_new()` under the
    /// mangled symbol, so the miss is structural rather than a sign that
    /// something is wrong. Whether that makes the miss harmless depends on
    /// what the consumer is proving — `nofree` refuses to trust foreign
    /// code not to free, and `may_throw` trusts `_new` exactly as far as
    /// its declared `throws` goes, which `handle_ctor_throws` reports off
    /// the synthesised ctor's own `HirFunction.throws`. The stdlib build
    /// refuses a handle class whose constructor declares an error set, so
    /// the flag is `false` for every shipped class; it is carried rather
    /// than assumed so that a consumer reads the fact and not the
    /// convention.
    UnresolvedCtor {
        /// The class whose ctor was looked up.
        class: TypeId,
        /// Whether that class is a stdlib handle class.
        stdlib_handle: bool,
        /// Whether the class's synthesised handle ctor declares `throws`.
        /// `false` whenever `stdlib_handle` is — `CtorIndex::edge` derives
        /// it under that flag, because only a handle class nominates a
        /// `handle_ctor` to read the set from.
        handle_ctor_throws: bool,
    },
    /// A vtable slot. The set of bodies it can reach is closed — codegen
    /// emits a `switch` over exactly the trait's dispatch rows — so a
    /// consumer holding those rows may expand this into precise edges, and
    /// one that does not must treat it as unknown.
    TraitSlot {
        /// The trait whose contract the slot belongs to.
        trait_id: TypeId,
        /// The slot's index into that trait's `methods`.
        method_index: TraitMethodIndex,
    },
    /// A call through a function value, or a cross-module import. Any body
    /// at all can sit behind it.
    ///
    /// `fn_abi` is read off the callee's own function type and carried rather
    /// than assumed, because the two ABIs answer differently: a value of
    /// `FnAbi::C` is a bare code address with no frame and no thread-local to
    /// leave a pending exception in, so a call through it cannot raise an Axle
    /// one. `None` is an import, or a site whose type says nothing — read as
    /// unknown, the direction a lost fact fails in.
    Opaque {
        /// The callee's ABI, when its function type names one.
        fn_abi: Option<axle_hir_core::ty::FnAbi>,
    },
    /// A compiler intrinsic (`Builtin` / `VectorBuiltin`): lowered inline,
    /// no Axle body, no call instruction into user code.
    Intrinsic,
}

impl CallEdge {
    /// The body this site enters, when the resolution found one.
    ///
    /// A consumer that only wants the graph's resolved edges reads this; one
    /// that must react to a miss matches the variants instead.
    pub(crate) fn callee(self) -> Option<FunctionId> {
        match self {
            CallEdge::Body(fid) | CallEdge::Ctor(fid) => Some(fid),
            CallEdge::UnresolvedBody
            | CallEdge::UnresolvedCtor { .. }
            | CallEdge::TraitSlot { .. }
            | CallEdge::Opaque { .. }
            | CallEdge::Intrinsic => None,
        }
    }

    /// Whether the miss means a body this program **cannot name** may run.
    ///
    /// Only `Opaque` says that: a function value or an import names no body
    /// `HirProgram` holds. `UnresolvedBody` is a **named** target the index
    /// missed, `UnresolvedCtor` a class whose ctor runs no body here, and a
    /// `TraitSlot` is the policy of a consumer holding the dispatch rows.
    pub(crate) fn is_unnameable_frame(self) -> bool {
        matches!(self, CallEdge::Opaque { .. })
    }
}
