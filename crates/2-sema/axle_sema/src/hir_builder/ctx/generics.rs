//! [`GenericsCtx`] — the monomorphisation state of one lowering run.
//!
//! Pipeline role: written and read by `hir_builder::stdlib_class::instantiate`
//! while a `Foo<i32>` is turned into a fresh substituted class or free
//! function. Empty for a program that names no generic, so nothing downstream
//! has to ask whether the run used generics at all.
//!
//! Entry invariant: every cache key was minted by [`InstantiationKey::of`] —
//! one door, so the class cache and the free-function cache cannot answer the
//! same argument list with two different identities.
//!
//! Exit invariant: a `(template, arguments)` pair maps to at most one instance
//! for the whole compilation. Full monomorphisation depends on it: two
//! distinct argument lists colliding on one key would share a single
//! substituted body, and every access through the wrong one would read the
//! other's `type_args`.

use std::collections::HashMap;

use axle_hir::{FunctionId, HirType, TypeId};

/// Identity of a concrete type-argument list — what both monomorphisation
/// caches key on.
///
/// [`HirType`] is `PartialEq` but deliberately neither `Eq` nor `Hash` (it
/// carries `Vec<HirType>` payloads with embedded floats), so a `Vec<HirType>`
/// cannot key a `HashMap` directly. Its **derived** `Debug` is the canonical
/// structural rendering used instead: it prints the interned [`TypeId`], so
/// `ArrayList<File>` and `ArrayList<Socket>` are two keys even though both
/// share the `i64` FFI dimension.
///
/// The newtype is the point. The rendering is a correctness contract —
/// distinct argument lists must render distinct strings, identical lists
/// identical strings — and a bare `String` key lets any call site invent its
/// own spelling of it. Minting is private to [`Self::of`], so the contract has
/// exactly one place to hold, and `test_instantiation_key_*` in
/// `stdlib_class::instantiate` is what holds it: a change to `HirType`'s
/// `Debug` derive that collided two lists (→ a shared body with the wrong
/// `type_args`) or over-distinguished one (→ a duplicate instantiation) fails
/// those tests rather than silently miscompiling.
///
/// Internal key only — never user-facing, so it is not a `pretty_type` job.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct InstantiationKey(String);

impl InstantiationKey {
    /// The identity of `args`. The only way to build one.
    pub(crate) fn of(args: &[HirType]) -> Self {
        Self(format!("{args:?}"))
    }
}

/// Generic-instantiation state: the two monomorphisation caches, the resolved
/// parameter bounds they are checked against, and the recursion depth that
/// bounds a runaway `Foo<Foo<Foo<…>>>`.
#[derive(Default)]
pub(crate) struct GenericsCtx {
    /// Full-monomorphisation cache for generic classes, keyed
    /// `(template_id, concrete-arg identity)`.
    pub instances: HashMap<(TypeId, InstantiationKey), TypeId>,

    /// Generic free-function monomorphisation cache, keyed
    /// `(template fid, concrete-arg identity)` — one specialised function per
    /// type-argument tuple.
    pub free_fns: HashMap<(FunctionId, InstantiationKey), FunctionId>,

    /// Resolved bounds per generic-class parameter, enforced at instantiation
    /// (E0601). Indexed by template class, then by parameter position.
    pub param_bounds: HashMap<TypeId, Vec<Vec<TypeId>>>,

    /// Exact types a trait's `impl Self` table covers — what lets a primitive
    /// satisfy a `<K: Trait>` bound with no class `implements`.
    pub trait_impl_self: HashMap<TypeId, Vec<HirType>>,

    /// `try_instantiate` recursion depth, capped against runaway generics by
    /// [`MAX_INSTANTIATE_DEPTH`](axle_common::limits::MAX_INSTANTIATE_DEPTH).
    pub depth: u32,
}
