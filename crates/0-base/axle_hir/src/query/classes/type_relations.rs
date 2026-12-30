//! Questions a check asks of the type table: who declares a field, what a base
//! chain reaches, which traits a type satisfies.
//!
//! Read-only derivations over [`HirProgram::types`] and the trait rows stamped
//! on it; each answers from stamped variants and rows, never from a name.

use axle_common::limits::MAX_INHERITANCE_DEPTH;
use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::naming;
use axle_hir_core::positions::{FieldIndex, TraitMethodIndex};
use axle_hir_core::ty::HirType;

use crate::program::{HirFunction, HirProgram, HirTraitMethod, HirTypeDef};

impl HirProgram {
    /// The name `owner` declares for the field at `index` — a field expression
    /// carries the index, the type table holds the name.
    ///
    /// `None` for an index the type does not declare: no path is better than an
    /// invented one in a diagnostic, and a caller that must name the field
    /// anyway has a fallback label for exactly that case.
    pub fn declared_field_name(&self, owner: TypeId, index: FieldIndex) -> Option<&str> {
        self.type_def(owner)
            .declared_fields()
            .get(index.index())
            .map(|field| field.name.as_str())
    }

    /// `true` when any base of `start` (excluding `start` itself) is a
    /// throwable. Depth-capped like every other base walk, so a cycle the AST
    /// pass has already reported cannot spin here.
    pub fn base_chain_reaches_throwable(&self, start: TypeId) -> bool {
        self.base_chain(start)
            .skip(1)
            .take(MAX_INHERITANCE_DEPTH)
            .any(|id| self.class_is_throwable(id))
    }

    /// `true` when `class_id` is a class sema synthesised from the stdlib
    /// metadata rather than one declared in the unit being compiled. The
    /// origin is stamped on the class: a synthesised class keeps its source
    /// method names and carries the FFI symbol in `link_symbol`, so nothing
    /// about a name tells it from a locally declared one.
    pub fn is_stdlib_synthesized_class(&self, class_id: TypeId) -> bool {
        self.type_def(class_id)
            .class_facts()
            .is_some_and(|facts| facts.origin.is_stdlib_synthesized())
    }

    /// `true` when some type declares `trait_id`: a dispatch row, an
    /// `impl`-self method, a trait-box row, or — for a value type no box can
    /// wrap, such as a template — the declaration itself, which is the only
    /// surface that reaches it.
    ///
    /// A box is minted for every declared `(trait, value)` pair, not only where
    /// a coercion site asks, so the pair's row exists whatever the coercion's
    /// reachability.
    pub fn trait_has_declarer(&self, trait_id: TypeId) -> bool {
        self.trait_dispatch_rows.keys().any(|(t, _)| *t == trait_id)
            || self.impl_methods.iter().any(|m| m.trait_id == trait_id)
            || self.trait_box_rows.iter().any(|r| r.trait_id == trait_id)
            || self.types.iter().any(|(id, def)| {
                matches!(def, HirTypeDef::Struct { .. } | HirTypeDef::Enum { .. })
                    && self.value_type_trait_closure(*id).contains(&trait_id)
            })
    }

    /// The body `trait_id`'s impl block gives `method` for `receiver`.
    pub fn impl_method(
        &self,
        trait_id: TypeId,
        receiver: &HirType,
        method: &str,
    ) -> Option<FunctionId> {
        self.impl_methods
            .iter()
            .find(|m| m.trait_id == trait_id && &m.receiver == receiver && m.method == method)
            .map(|m| m.function)
    }

    /// The traits whose impl blocks give `receiver` a method named `method`,
    /// each once, in the order their rows were recorded. More than one is a
    /// bare `value.method()` no trait can answer alone.
    pub fn traits_giving(&self, receiver: &HirType, method: &str) -> Vec<TypeId> {
        let mut traits: Vec<TypeId> = Vec::new();
        for row in &self.impl_methods {
            if &row.receiver == receiver && row.method == method && !traits.contains(&row.trait_id)
            {
                traits.push(row.trait_id);
            }
        }
        traits
    }

    /// The type of the injected `self` parameter of an impl-block or grafted
    /// default body for `receiver`: a class or struct takes it by pointer,
    /// every other target by value.
    pub fn impl_receiver_param(&self, receiver: &HirType) -> HirType {
        let HirType::User(id) = receiver else {
            return receiver.clone();
        };
        if matches!(
            self.type_def(*id),
            HirTypeDef::Struct { .. } | HirTypeDef::Class { .. }
        ) {
            return HirType::heap_owned_class(*id);
        }
        receiver.clone()
    }

    /// The trait contracts the method `f` honours: every contract of its name
    /// in the closure of traits its class declares. Empty for a function
    /// that is no class method.
    ///
    /// A contract fixes the convention of each parameter for every
    /// declarer, so a rule about what a signature *chose* to declare has to
    /// leave out what a contract imposed.
    pub fn contracts_honoured_by<'a>(&'a self, f: &'a HirFunction) -> Vec<&'a HirTraitMethod> {
        let Some(class) = f.kind.class() else {
            return Vec::new();
        };
        let name = naming::short_method_name(&f.name);
        self.declared_trait_closure(class)
            .into_iter()
            .filter_map(|trait_id| self.trait_method(trait_id, name))
            .collect()
    }

    /// The contract method `trait_id` declares under `name`.
    pub fn trait_method(&self, trait_id: TypeId, name: &str) -> Option<&HirTraitMethod> {
        let HirTypeDef::Trait { methods, .. } = self.type_def(trait_id) else {
            return None;
        };
        methods.iter().find(|m| m.name == name)
    }

    /// The contract method a [`HirCallTarget::TraitMethod`] names. `None` for an
    /// id the program does not hold, or that is no trait.
    ///
    /// [`HirCallTarget::TraitMethod`]: crate::expr::HirCallTarget::TraitMethod
    pub fn trait_method_at(
        &self,
        trait_id: TypeId,
        index: TraitMethodIndex,
    ) -> Option<&HirTraitMethod> {
        match self.try_type_def(trait_id)? {
            HirTypeDef::Trait { methods, .. } => methods.get(index.index()),
            HirTypeDef::Class { .. }
            | HirTypeDef::Exception { .. }
            | HirTypeDef::Struct { .. }
            | HirTypeDef::Enum { .. }
            | HirTypeDef::Alias { .. } => None,
        }
    }

    /// `true` when `receiver` answers every contract method of `trait_id`.
    pub fn impl_answers_every_method(&self, trait_id: TypeId, receiver: &HirType) -> bool {
        let HirTypeDef::Trait { methods, .. } = self.type_def(trait_id) else {
            return false;
        };
        methods
            .iter()
            .all(|m| self.impl_method(trait_id, receiver, &m.name).is_some())
    }
}
