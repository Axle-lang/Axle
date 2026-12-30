//! Accessors on [`HirTypeDef`] — what every shape of a definition is asked
//! the same way: its method table, name, fields, base and class facts.
//!
//! Each answer is an exhaustive match over the variants, so a new shape has to
//! decide what it carries before any reader compiles. The type itself and its
//! sub-shapes live in [`crate::program::model::type_def`].

use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::positions::FieldIndex;

use crate::program::ClassFacts;

use crate::program::model::type_def::{DeclaredKind, HirField, HirTraitMethod, HirTypeDef};

impl HirTypeDef {
    /// The word that opens the declaration of a type whose header lists traits
    /// after its name. `None` for the kinds that list none there.
    pub fn trait_header_keyword(&self) -> Option<&'static str> {
        match self {
            HirTypeDef::Class { .. } => Some("class"),
            HirTypeDef::Struct { .. } => Some("struct"),
            HirTypeDef::Enum { .. } => Some("enum"),
            HirTypeDef::Exception { .. } | HirTypeDef::Trait { .. } | HirTypeDef::Alias { .. } => {
                None
            }
        }
    }

    /// The functions a definition's method table names, in [`MethodId`] order.
    /// Empty for a trait, whose `methods` are contract signatures rather than
    /// bodies, and for an alias.
    ///
    /// [`MethodId`]: axle_hir_core::ids::MethodId
    pub fn method_slots(&self) -> &[FunctionId] {
        match self {
            HirTypeDef::Class { methods, .. }
            | HirTypeDef::Exception { methods, .. }
            | HirTypeDef::Struct { methods, .. }
            | HirTypeDef::Enum { methods, .. } => methods,
            HirTypeDef::Trait { .. } | HirTypeDef::Alias { .. } => &[],
        }
    }

    /// The generic template this definition instantiates, `None` for a template,
    /// for a non-generic type and for every shape that cannot be generic.
    ///
    /// An instance is a record the compiler makes for each distinct argument list
    /// (`Box<i32>`); the author wrote only the template, so a tool that lists what
    /// was written skips the instances.
    pub fn instantiated_from(&self) -> Option<TypeId> {
        match self {
            HirTypeDef::Struct { template_id, .. } | HirTypeDef::Class { template_id, .. } => {
                *template_id
            }
            HirTypeDef::Exception { .. }
            | HirTypeDef::Trait { .. }
            | HirTypeDef::Enum { .. }
            | HirTypeDef::Alias { .. } => None,
        }
    }

    /// The traits a definition lists as implemented — the ones a call through a
    /// trait slot may select one of its methods for. Empty for a trait and an
    /// alias.
    pub fn declared_traits(&self) -> &[TypeId] {
        match self {
            HirTypeDef::Class { traits, .. } | HirTypeDef::Exception { traits, .. } => traits,
            HirTypeDef::Struct { traits, .. } | HirTypeDef::Enum { traits, .. } => traits,
            HirTypeDef::Trait { .. } | HirTypeDef::Alias { .. } => &[],
        }
    }

    /// The empty definition pass 1 reserves for a declaration of `kind`.
    ///
    /// **Kind-correct on purpose.** A reservation that claimed to be a struct
    /// whatever the declaration said made two rules answer wrongly for any type
    /// declared below its use: `b as i32` on an `enum` became a hard "invalid
    /// cast", and a brace-initialised `class` slipped past the refusal that
    /// exists because brace-init cannot populate a runtime type tag — the
    /// object came out untagged and `c is C` answered `false`.
    ///
    /// Its **contents** are still empty, and that is why
    /// [`HirProgram::resolved_def`] refuses to hand a reservation out: an
    /// emptiness read as data is the permissive answer everywhere
    /// (`variants.iter().all(…)` over no variants is `true`), and for
    /// `is_inert_value_type` the permissive answer is a double free.
    ///
    /// [`HirProgram::resolved_def`]: crate::program::HirProgram::resolved_def
    pub fn reserved(kind: DeclaredKind, name: &str, span: Span) -> Self {
        let name = name.to_string();
        match kind {
            DeclaredKind::Struct => HirTypeDef::Struct {
                name,
                fields: Vec::new(),
                traits: Vec::new(),
                methods: Vec::new(),
                type_params: Vec::new(),
                type_args: Vec::new(),
                template_id: None,
                span,
            },
            DeclaredKind::Class => HirTypeDef::Class {
                name,
                base: None,
                traits: Vec::new(),
                fields: Vec::new(),
                methods: Vec::new(),
                type_params: Vec::new(),
                type_args: Vec::new(),
                template_id: None,
                facts: Default::default(),
                span,
            },
            DeclaredKind::Exception => HirTypeDef::Exception {
                name,
                base: None,
                traits: Vec::new(),
                fields: Vec::new(),
                methods: Vec::new(),
                span,
            },
            DeclaredKind::Trait => HirTypeDef::Trait {
                name,
                type_params: Vec::new(),
                methods: Vec::new(),
                extends: Vec::new(),
                span,
            },
            DeclaredKind::Enum => HirTypeDef::Enum {
                name,
                // The declared backing is read off the `: T` annotation during
                // lowering; a reservation has not seen it. Nothing may read it
                // from here — `scalar_signedness` collects it from the
                // completed table, which is the only place it is true.
                backing: axle_hir_core::ty::HirType::I32,
                variants: Vec::new(),
                traits: Vec::new(),
                methods: Vec::new(),
                span,
            },
            DeclaredKind::Alias => HirTypeDef::Alias {
                name,
                target: axle_hir_core::ty::HirType::Error,
                span,
            },
        }
    }

    /// The declared name, which every shape carries.
    ///
    /// Total rather than fallible: a definition with no name cannot be
    /// built, so a caller that wants to print one has nothing to handle.
    pub fn name(&self) -> &str {
        match self {
            HirTypeDef::Class { name, .. }
            | HirTypeDef::Struct { name, .. }
            | HirTypeDef::Exception { name, .. }
            | HirTypeDef::Trait { name, .. }
            | HirTypeDef::Enum { name, .. }
            | HirTypeDef::Alias { name, .. } => name,
        }
    }

    /// The declared fields of a class-like definition, or `None` for a shape
    /// that has none.
    ///
    /// [`HirTypeDef::Class`] and [`HirTypeDef::Exception`] are the two that
    /// carry them: an exception is a structural twin of a class, laid out the
    /// same way. A struct's members are a different list with a different
    /// contract, and trait, enum and alias declare no storage at all.
    pub fn class_fields(&self) -> Option<&[HirField]> {
        match self {
            HirTypeDef::Class { fields, .. } | HirTypeDef::Exception { fields, .. } => Some(fields),
            HirTypeDef::Struct { .. }
            | HirTypeDef::Trait { .. }
            | HirTypeDef::Enum { .. }
            | HirTypeDef::Alias { .. } => None,
        }
    }

    /// The fields a value of this definition stores, in declaration order — the
    /// list a field expression's `index` counts into. Empty for trait, enum and
    /// alias, which declare no storage.
    pub fn declared_fields(&self) -> &[HirField] {
        match self {
            HirTypeDef::Struct { fields, .. }
            | HirTypeDef::Class { fields, .. }
            | HirTypeDef::Exception { fields, .. } => fields,
            HirTypeDef::Trait { .. } | HirTypeDef::Enum { .. } | HirTypeDef::Alias { .. } => &[],
        }
    }

    /// The methods a trait asks its implementors for, in the order its slots are numbered.
    /// Empty for every other definition, which declares bodies and no contract.
    pub fn contract_methods(&self) -> &[HirTraitMethod] {
        match self {
            HirTypeDef::Trait { methods, .. } => methods,
            HirTypeDef::Struct { .. }
            | HirTypeDef::Class { .. }
            | HirTypeDef::Exception { .. }
            | HirTypeDef::Enum { .. }
            | HirTypeDef::Alias { .. } => &[],
        }
    }

    /// [`Self::contract_methods`], for writing.
    pub fn contract_methods_mut(&mut self) -> &mut [HirTraitMethod] {
        match self {
            HirTypeDef::Trait { methods, .. } => methods,
            HirTypeDef::Struct { .. }
            | HirTypeDef::Class { .. }
            | HirTypeDef::Exception { .. }
            | HirTypeDef::Enum { .. }
            | HirTypeDef::Alias { .. } => &mut [],
        }
    }

    /// `Owner.field`, as the source spells both. A field this definition does not declare
    /// is told by its index.
    pub fn field_path(&self, index: FieldIndex) -> String {
        match self.declared_fields().get(index.index()) {
            Some(field) => format!("{}.{}", self.name(), field.name),
            None => format!("{}.{index}", self.name()),
        }
    }

    /// The base this definition extends, or `None` for a root or a shape that
    /// cannot extend one. Reads the same field [`Self::class_fields`] reads
    /// its list from, for the same two variants.
    pub fn base_class(&self) -> Option<TypeId> {
        match self {
            HirTypeDef::Class { base, .. } | HirTypeDef::Exception { base, .. } => *base,
            HirTypeDef::Struct { .. }
            | HirTypeDef::Trait { .. }
            | HirTypeDef::Enum { .. }
            | HirTypeDef::Alias { .. } => None,
        }
    }

    /// The sema-decided facts of a class definition, or `None` for a type
    /// that carries none.
    ///
    /// Only [`HirTypeDef::Class`] carries them. [`HirTypeDef::Exception`] is a
    /// structural twin but a distinct circuit — it is never dispatched through
    /// an RTTI tag, its hierarchy is rooted at `Exception`, and its layout is
    /// fixed by the runtime `ExceptionPayload` ABI — so none of the layout
    /// decisions in [`ClassFacts`] apply to it. Struct, trait, enum and alias
    /// are not heap aggregates at all.
    pub fn class_facts(&self) -> Option<&ClassFacts> {
        match self {
            HirTypeDef::Class { facts, .. } => Some(facts),
            HirTypeDef::Struct { .. }
            | HirTypeDef::Exception { .. }
            | HirTypeDef::Trait { .. }
            | HirTypeDef::Enum { .. }
            | HirTypeDef::Alias { .. } => None,
        }
    }

    /// Mutable mirror of [`Self::class_facts`] — the way a sema pass stamps a
    /// class fact without re-matching the variant at every writer.
    pub fn class_facts_mut(&mut self) -> Option<&mut ClassFacts> {
        match self {
            HirTypeDef::Class { facts, .. } => Some(facts),
            HirTypeDef::Struct { .. }
            | HirTypeDef::Exception { .. }
            | HirTypeDef::Trait { .. }
            | HirTypeDef::Enum { .. }
            | HirTypeDef::Alias { .. } => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEMPLATE: TypeId = TypeId::new(4);

    fn struct_instance_of(template_id: Option<TypeId>) -> HirTypeDef {
        HirTypeDef::Struct {
            name: "Pair<i32>".into(),
            fields: Vec::new(),
            traits: Vec::new(),
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id,
            span: Span::dummy(),
        }
    }

    #[test]
    fn test_instantiated_from_names_the_template_of_an_instance() {
        assert_eq!(
            struct_instance_of(Some(TEMPLATE)).instantiated_from(),
            Some(TEMPLATE)
        );
    }

    #[test]
    fn test_instantiated_from_is_none_for_what_the_author_wrote() {
        assert_eq!(struct_instance_of(None).instantiated_from(), None);
        let reserved = HirTypeDef::reserved(DeclaredKind::Class, "Box", Span::dummy());
        assert_eq!(reserved.instantiated_from(), None);
    }
}
