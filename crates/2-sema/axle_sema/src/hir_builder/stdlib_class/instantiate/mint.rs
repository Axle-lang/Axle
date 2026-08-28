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

use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::tables::InstanceLocality;
use axle_diagnostics::Span;
use axle_hir::{ClassOrigin, HirField, HirType, HirTypeDef, TypeId};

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
                facts: axle_hir::ClassFacts {
                    origin,
                    ..Default::default()
                },
            });
            // A stdlib generic instantiation shares the frozen-layout contract of
            // its template (see `HirProgram::stdlib_classes`): keep its header. A
            // struct carries no header to keep.
            ctx.program.stdlib_classes.insert(id);
            id
        }
    };
    if let Some(m) = template_module {
        ctx.program.set_type_module(id, m);
    }
    id
}

/// Whether the instantiation counts as declared in the unit being compiled.
///
/// A stdlib class is synthesised *into* the using unit on `use`, so its template
/// sits in the local name table exactly like a user declaration;
/// `stdlib_classes` is what separates them. The answer decides whether the
/// instantiation's `private` fields are reachable, so it is read here rather than
/// inferred from the name table.
pub(super) fn locality(ctx: &LowerCtx, template_id: TypeId) -> InstanceLocality {
    if ctx.program.stdlib_classes.contains(&template_id) {
        InstanceLocality::FromStdlib
    } else {
        InstanceLocality::DeclaredHere
    }
}
