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

use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::ty::HirType;

use super::LowerCtx;
use crate::hir_builder::stdlib_class;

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

/// The generic declaration a type parameter belongs to.
///
/// `T` written in `Box<T>` and `T` written in `fn fill<T>` are both parameter 0
/// of their own declaration, so an application over one belongs to whichever
/// declaration is being lowered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum GenericOwner {
    /// A class: its members share its parameters.
    Class(TypeId),
    /// A free function.
    Function(FunctionId),
}

/// Generic-instantiation state: the two monomorphisation caches, the resolved
/// parameter bounds they are checked against, the abstract instances each
/// template names, and the recursion depth that bounds a runaway
/// `Foo<Foo<Foo<…>>>`.
#[derive(Default)]
pub(crate) struct GenericsCtx {
    /// Full-monomorphisation cache for generic classes and structs, keyed
    /// `(template_id, concrete-arg identity)`. Program-wide, while the name
    /// table that resolves an instance by name is per crate: read only through
    /// [`LowerCtx::cached_instance`], which projects the name into the crate
    /// being lowered, and written only through [`LowerCtx::remember_instance`].
    instances: HashMap<(TypeId, InstantiationKey), TypeId>,

    /// Generic free-function monomorphisation cache, keyed
    /// `(template fid, concrete-arg identity)` — one specialised function per
    /// type-argument tuple. A function is reached by id, so it has no per-crate
    /// projection to keep in step.
    free_fns: HashMap<(FunctionId, InstantiationKey), FunctionId>,

    /// Resolved bounds per generic-class parameter, enforced at instantiation
    /// (E0601). Indexed by template class, then by parameter position.
    pub param_bounds: HashMap<TypeId, Vec<Vec<TypeId>>>,

    /// Exact types a trait's impl blocks equip — what lets a primitive
    /// satisfy a `<K: Trait>` bound with no class declaring it.
    pub trait_impl_targets: HashMap<TypeId, Vec<HirType>>,

    /// `try_instantiate` recursion depth, capped against runaway generics by
    /// [`MAX_INSTANTIATE_DEPTH`](axle_common::limits::MAX_INSTANTIATE_DEPTH).
    pub depth: u32,

    /// The class or generic function being lowered. What a generic application
    /// written in its body means depends on it: `T` there is a parameter of
    /// *this* declaration, so `Wrapper<T>` is an abstract instance owned by it.
    /// Written only by [`LowerCtx::with_template_in_progress`], so it is `None`
    /// outside such a body and restored on the way out.
    template_in_progress: Option<GenericOwner>,

    /// For each generic template, the abstract instances its members name, in
    /// the order they were first named — an instance's own arguments are named
    /// before it, so resolving them in order resolves the arguments first.
    /// What the template's instantiation rebinds to concrete instances.
    abstract_uses: HashMap<GenericOwner, Vec<TypeId>>,

    /// Owned elements a carried-body collection was instantiated with while the
    /// element's declaration was still a reservation. Judged once the crate's
    /// declarations are lowered, so the refusal does not depend on source order.
    pub(crate) awaited_elements: Vec<AwaitedElement>,
}

/// One owned element awaiting its declaration: the type the collection was
/// instantiated with and the span of that instantiation.
#[derive(Debug, Clone)]
pub(crate) struct AwaitedElement {
    pub(crate) ty: HirType,
    pub(crate) span: Span,
}

impl GenericsCtx {
    /// The specialisation of a free function already cut for these arguments.
    pub(crate) fn cached_free_fn(
        &self,
        key: &(FunctionId, InstantiationKey),
    ) -> Option<FunctionId> {
        self.free_fns.get(key).copied()
    }

    /// Record the specialisation cut for `key`.
    pub(crate) fn remember_free_fn(
        &mut self,
        key: (FunctionId, InstantiationKey),
        fid: FunctionId,
    ) {
        self.free_fns.insert(key, fid);
    }

    /// How many specialisations exist; names the next one apart from the rest.
    pub(crate) fn free_fn_count(&self) -> usize {
        self.free_fns.len()
    }

    /// Record that the template being lowered names the abstract instance
    /// `instance`. A no-op outside a generic body, where no template owns it.
    pub(crate) fn note_abstract_use(&mut self, instance: TypeId) {
        if let Some(template) = self.template_in_progress {
            self.note_abstract_use_of(template, instance);
        }
    }

    /// Record that `template` names the abstract instance `instance`.
    pub(crate) fn note_abstract_use_of(&mut self, template: GenericOwner, instance: TypeId) {
        let uses = self.abstract_uses.entry(template).or_default();
        if !uses.contains(&instance) {
            uses.push(instance);
        }
    }

    /// The abstract instances `template` names.
    pub(crate) fn abstract_uses_of(&self, template: GenericOwner) -> &[TypeId] {
        match self.abstract_uses.get(&template) {
            Some(uses) => uses,
            None => &[],
        }
    }

    /// `true` when an application of the class `template` is being written in the
    /// body of another generic declaration, which the application then belongs to.
    pub(crate) fn applies_elsewhere(&self, template: TypeId) -> bool {
        self.template_in_progress
            .is_some_and(|owner| owner != GenericOwner::Class(template))
    }
}

impl LowerCtx {
    /// The instance already minted for `key`, with its pretty name made
    /// resolvable in the crate being lowered.
    ///
    /// The cache spans the merged program and the name table one crate, so a
    /// hit on an instance a dependency minted must leave the same trace a miss
    /// leaves; serving both from this door is what guarantees it.
    pub(crate) fn cached_instance(&mut self, key: &(TypeId, InstantiationKey)) -> Option<TypeId> {
        let instance = self.generics.instances.get(key).copied()?;
        self.bind_instance_name(instance);
        Some(instance)
    }

    /// Record the instance minted for `key` and bind its name, the miss-side
    /// half of [`Self::cached_instance`].
    pub(crate) fn remember_instance(&mut self, key: (TypeId, InstantiationKey), instance: TypeId) {
        self.generics.instances.insert(key, instance);
        self.bind_instance_name(instance);
    }

    /// A nested occurrence (`Pair<i64, i64>[]`) resolves by the instance's
    /// pretty name, which no source identifier can spell.
    fn bind_instance_name(&mut self, instance: TypeId) {
        if let Some(pretty) = stdlib_class::instance_type_name(self, instance) {
            self.naming.ids.bind_instance_name(pretty, instance);
        }
    }

    /// Run `f` with `template` recorded as the declaration being lowered, then
    /// restore the previous value.
    pub(crate) fn with_template_in_progress<R>(
        &mut self,
        template: GenericOwner,
        f: impl FnOnce(&mut Self) -> R,
    ) -> R {
        let outer = self.generics.template_in_progress.replace(template);
        let result = f(self);
        self.generics.template_in_progress = outer;
        result
    }
}
