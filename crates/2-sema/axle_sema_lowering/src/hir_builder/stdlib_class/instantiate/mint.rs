//! Which `HirTypeDef` an instantiation pushes.
//!
//! The whole instantiation path is shared — argument resolution, arity, bounds,
//! the instance cache, the field-layout clone, the method clones — and diverges
//! at exactly one point: what gets minted. A class carries a base, its traits and
//! a `ClassFacts`, and inherits its template's frozen-layout registration; a
//! struct is a bare value layout, and each instantiation **is** its own LLVM
//! type, which is what lets a generic struct be an inline array element.
//!
//! That single divergence lives here so the shared path reads as shared.

use axle_diagnostics::Span;
use axle_hir_core::ids::TypeId;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::ClassOrigin;

use axle_hir::program::{HirField, HirTypeDef, TraitEdgeArgs};

use super::rebinding::Rebinding;
use super::substitute;
use crate::hir_builder::ctx::LowerCtx;

/// Which template shape is being instantiated.
pub(super) enum TemplateShape {
    Class {
        base: Option<TypeId>,
        traits: Vec<TypeId>,
    },
    Struct {
        implements: Vec<TypeId>,
    },
}

/// The data-free name of a [`TemplateShape`], for the tests that must cover
/// every shape: a shape added to the enum breaks [`TemplateShape::kind`], and
/// the variant that fixes it breaks the exhaustive matches written on this one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TemplateKind {
    /// A generic class.
    Class,
    /// A generic struct.
    Struct,
}

#[cfg(test)]
impl TemplateShape {
    /// The shape without its payload.
    pub(crate) fn kind(&self) -> TemplateKind {
        match self {
            Self::Class { .. } => TemplateKind::Class,
            Self::Struct { .. } => TemplateKind::Struct,
        }
    }
}

/// Everything the mint needs, as one named group rather than seven positionals
/// (CONV-014) — several of them are `TypeId` / `Vec<…>` shaped alike, so a
/// positional list would invite an inversion that type-checks.
pub(super) struct MintPlan<'a> {
    pub(super) shape: TemplateShape,
    pub(super) pretty_name: String,
    pub(super) substituted_fields: Vec<HirField>,
    pub(super) resolved_args: &'a [HirType],
    pub(super) template_id: TypeId,
    pub(super) origin: ClassOrigin,
    pub(super) span: Span,
}

/// A template and the instantiation just minted from it, with the arguments
/// that made it.
pub(super) struct Instantiated<'a> {
    pub(super) template_id: TypeId,
    pub(super) instance_id: TypeId,
    pub(super) resolved_args: &'a [HirType],
    /// What the template's abstract instances resolve to under those arguments.
    pub(super) rebinding: &'a Rebinding,
}

impl Instantiated<'_> {
    /// Copy the template's trait-edge arguments onto the instance, with the
    /// class's own parameters substituted (`class Box<T> : Iterator<T>` at `i32`
    /// carries `[i32]`), so conformance reads concrete arguments off the
    /// instance and a reader never substitutes twice.
    pub(super) fn carry_trait_edges(&self, ctx: &mut LowerCtx) {
        let carried: Vec<TraitEdgeArgs> = ctx
            .program
            .trait_edge_args
            .iter()
            .filter(|edge| edge.class == self.template_id)
            .map(|edge| self.edge_on_instance(edge))
            .collect();
        for edge in carried {
            ctx.program.record_trait_edge_args(edge);
        }
    }

    fn edge_on_instance(&self, edge: &TraitEdgeArgs) -> TraitEdgeArgs {
        TraitEdgeArgs {
            class: self.instance_id,
            trait_id: edge.trait_id,
            args: edge
                .args
                .iter()
                .map(|arg| self.rebinding.ty(&substitute(arg, self.resolved_args)))
                .collect(),
        }
    }
}

/// Push the instantiation's type definition and return its fresh `TypeId`.
///
/// `methods` is left empty on purpose: the per-method clones need this id for
/// their `HirFunctionKind::Method.class`, so they run after this returns.
pub(super) fn instance(ctx: &mut LowerCtx, plan: MintPlan<'_>) -> TypeId {
    let MintPlan {
        shape,
        pretty_name,
        substituted_fields,
        resolved_args,
        template_id,
        origin,
        span,
    } = plan;
    // An instantiation is declared wherever its template is: `ArrayList<i64>`
    // belongs to the module that wrote `class ArrayList<T>`, not to the one
    // that first named the substitution.
    let template_module = ctx.program.type_module(template_id).map(str::to_string);
    let id = match shape {
        TemplateShape::Struct { implements } => ctx.program.push_type(HirTypeDef::Struct {
            name: pretty_name,
            fields: substituted_fields,
            implements,
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: resolved_args.to_vec(),
            template_id: Some(template_id),
            span,
        }),
        TemplateShape::Class { base, traits } => {
            let id = ctx.program.push_type(HirTypeDef::Class {
                name: pretty_name,
                base,
                traits,
                fields: substituted_fields,
                methods: Vec::new(),
                type_params: Vec::new(),
                type_args: resolved_args.to_vec(),
                template_id: Some(template_id),
                span,
                facts: axle_hir::program::ClassFacts {
                    origin,
                    ..Default::default()
                },
            });
            // A stdlib generic instantiation shares the frozen-layout contract of
            // its template (see `HirProgram::stdlib_classes`): `rtti_layout` keeps its
            // header unless every method is defined in this unit and nothing
            // compiled in `stdlib.bc` can hand it back. A struct has no header.
            ctx.program.add_stdlib_class(id);
            id
        }
    };
    if let Some(m) = template_module {
        ctx.program.set_type_module(id, m);
    }
    id
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_template_shape_kind_names_each_shape() {
        let class = TemplateShape::Class {
            base: None,
            traits: Vec::new(),
        };
        let value = TemplateShape::Struct {
            implements: Vec::new(),
        };
        assert_eq!(class.kind(), TemplateKind::Class);
        assert_eq!(value.kind(), TemplateKind::Struct);
    }
}
