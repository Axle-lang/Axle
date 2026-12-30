//! Minting one instantiation: from a template and validated arguments to a
//! registered, cached class or struct instance.
//!
//! Entry: a [`Build`] — the template read off its definition and arguments that
//! passed `Site::check`. Exit: the instance's `HirType`, its methods cloned and
//! rebound, its field layout and dispatch table installed, its cache entry
//! written; or `HirType::Error` with the diagnostic already filed.
//!
//! An instantiation over concrete arguments is a real class. One over arguments
//! that still name a type parameter is an **abstract instance** — the same
//! class minted in the enclosing template's parameter space, recorded as that
//! template's use so its own instantiation can rebind it
//! ([`super::rebinding`]).

use std::collections::{HashMap, HashSet};

use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::FieldSlot;

use axle_hir::pretty;
use axle_hir::program::{HirField, HirTypeDef};

use super::method_clone::{clone_method_for_instance, Instantiation};
use super::mint::{self, TemplateShape};
use super::rebinding::Rebinding;
use super::subst::substitute;
use super::{
    element_ownership, fuse_entries, queries, table_rebuild, when_materialise, wrap_class_or_handle,
};
use crate::error::SemanticError;
use crate::hir_builder::ctx::{GenericOwner, InstantiationKey, LowerCtx};

/// The parts of a generic template an instantiation clones.
pub(super) struct Template {
    pub(super) shape: TemplateShape,
    pub(super) arity: usize,
    pub(super) fields: Vec<HirField>,
    pub(super) methods: Vec<FunctionId>,
}

/// What a definition is, asked as "can it be instantiated?".
pub(super) enum Candidate {
    Generic(Template),
    /// A class or struct that declares no type parameter.
    NonGeneric,
    /// Neither — a builtin wrapper like `Future<T>`, left to the standard
    /// resolver.
    NotATemplate,
}

impl Template {
    /// Classify `def`. A generic **struct** shares every step of the
    /// instantiation path except the mint: it is a value type, so it has no
    /// base, no vtable and no RTTI header, and each instantiation is its own
    /// LLVM layout. That is what lets one be an array element with the
    /// instantiation's own stride.
    pub(super) fn classify(def: HirTypeDef) -> Candidate {
        match def {
            HirTypeDef::Class {
                type_params,
                fields,
                methods,
                base,
                traits,
                ..
            } if !type_params.is_empty() => Candidate::Generic(Self {
                shape: TemplateShape::Class { base, traits },
                arity: type_params.len(),
                fields,
                methods,
            }),
            HirTypeDef::Struct {
                type_params,
                fields,
                methods,
                traits,
                ..
            } if !type_params.is_empty() => Candidate::Generic(Self {
                shape: TemplateShape::Struct { traits },
                arity: type_params.len(),
                fields,
                methods,
            }),
            HirTypeDef::Class { .. } | HirTypeDef::Struct { .. } => Candidate::NonGeneric,
            _ => Candidate::NotATemplate,
        }
    }
}

/// Everything one instantiation needs, as one named group (CONV-014).
pub(super) struct Build<'a> {
    pub(super) name: &'a str,
    pub(super) template_id: TypeId,
    pub(super) template: Template,
    pub(super) resolved_args: Vec<HirType>,
    pub(super) mono_dims: Vec<&'static str>,
    pub(super) span: Span,
}

/// A template method that could not be cloned into the instance, or a fusion
/// rewrite that disagreed with the check that admitted it. Always genuine
/// drift — an invalid template id or a mangling failure — so the
/// instantiation fails rather than emit a body naming something the instance
/// no longer has.
struct MemberCloneFailed;

/// The instance just pushed, before its members exist.
struct Minted {
    instance_id: TypeId,
    fusion: Option<fuse_entries::Plan>,
}

/// The template's methods as cloned into the instance.
struct ClonedMethods {
    /// In template order: the instance's `methods` list is this vector, and a
    /// `MethodId` is a position in it.
    ids: Vec<FunctionId>,
    /// Template function → its clone, which drives the dispatch-table rebuild
    /// (re-parsing a mangled name would mis-split it).
    by_template: HashMap<FunctionId, FunctionId>,
}

impl Build<'_> {
    /// Mint the instance of the template over the resolved arguments, or hand
    /// back the cached one.
    pub(super) fn instance(self, ctx: &mut LowerCtx) -> HirType {
        let abstract_args = self
            .resolved_args
            .iter()
            .any(|arg| ctx.program.type_is_abstract(arg));
        // Keyed on the arguments themselves, not their FFI dimension.
        let cache_key = (self.template_id, InstantiationKey::of(&self.resolved_args));
        if let Some(existing) = ctx.cached_instance(&cache_key) {
            if abstract_args {
                self.note_reuse(ctx, existing);
            }
            return wrap_class_or_handle(ctx, existing);
        }

        let Self {
            name,
            template_id,
            template,
            resolved_args,
            mono_dims,
            span,
        } = self;
        let Template {
            shape,
            fields,
            methods,
            ..
        } = template;
        // The fields and bodies are written in terms of the rebound instances.
        let owner = GenericOwner::Class(template_id);
        let rebinding = Rebinding::of_template(ctx, owner, &resolved_args, span);
        // Methods reached only through a sibling store a moved element.
        let internal_helpers = element_ownership::internal_helper_fids(ctx, template_id, &methods);
        // Backing `string[]` fields, shared by the method clones and the
        // instance's teardown.
        let owned_string_fields: HashSet<FieldIndex> =
            element_ownership::owned_string_array_fields(&fields, &resolved_args)
                .into_iter()
                .collect();
        let cut = Cut {
            name,
            template_id,
            fields,
            methods,
            resolved_args,
            mono_dims,
            span,
            rebinding,
            abstract_args,
            internal_helpers,
            owned_string_fields,
        };
        let Ok(instance_id) = cut.run(ctx, shape) else {
            ctx.errors
                .push(SemanticError::generic_method_clone_failed(name, span));
            return HirType::Error;
        };

        ctx.remember_instance(cache_key, instance_id);
        if abstract_args {
            ctx.generics.note_abstract_use(instance_id);
        }
        wrap_class_or_handle(ctx, instance_id)
    }

    /// Record `existing` and the abstract instances it depends on as uses of
    /// the class being lowered, dependencies first.
    fn note_reuse(&self, ctx: &mut LowerCtx, existing: TypeId) {
        let owner = GenericOwner::Class(self.template_id);
        Rebinding::of_template(ctx, owner, &self.resolved_args, self.span);
        ctx.generics.note_abstract_use(existing);
    }
}

/// One instantiation being cut: what its phases share.
struct Cut<'a> {
    name: &'a str,
    template_id: TypeId,
    fields: Vec<HirField>,
    methods: Vec<FunctionId>,
    resolved_args: Vec<HirType>,
    mono_dims: Vec<&'static str>,
    span: Span,
    rebinding: Rebinding,
    /// `true` when `resolved_args` still name a type parameter.
    abstract_args: bool,
    internal_helpers: HashSet<FunctionId>,
    owned_string_fields: HashSet<FieldIndex>,
}

impl Cut<'_> {
    /// Mint the instance, clone its methods, then install the tables that make
    /// it reachable. Returns the instance's id.
    fn run(&self, ctx: &mut LowerCtx, shape: TemplateShape) -> Result<TypeId, MemberCloneFailed> {
        let minted = self.mint(ctx, shape);
        let cloned = self.clone_methods(ctx, minted.instance_id)?;
        self.install_layout(ctx, &minted, &cloned)?;
        self.register(ctx, minted.instance_id, &cloned);
        Ok(minted.instance_id)
    }

    /// The instantiation's view the method clones share.
    fn instantiation(&self, instance_id: TypeId) -> Instantiation<'_> {
        Instantiation {
            template_class_name: self.name,
            mono_dims: &self.mono_dims,
            resolved_args: &self.resolved_args,
            template_id: self.template_id,
            instance_id,
            internal_helpers: &self.internal_helpers,
            owned_string_fields: &self.owned_string_fields,
            rebinding: &self.rebinding,
            abstract_args: self.abstract_args,
        }
    }

    /// Push the instance's definition with empty `methods`: the clones need
    /// its id. `fuse_entries::plan` may fuse two parallel type-parameter arrays
    /// into one array of pairs.
    fn mint(&self, ctx: &mut LowerCtx, shape: TemplateShape) -> Minted {
        let substituted_fields: Vec<HirField> = self
            .fields
            .iter()
            .map(|f| HirField {
                name: f.name.clone(),
                ty: self.rebinding.ty(&substitute(&f.ty, &self.resolved_args)),
                span: f.span,
                // Monomorphisation preserves the template field's declared
                // visibility — `ArrayList<File>.cap` is as private as
                // `ArrayList<T>.cap`.
                visibility: f.visibility,
            })
            .collect();
        // Named by the arguments (`ArrayList<File>`), not the FFI dimension. The
        // name identifies the instance in the name table, so it takes the
        // spelling that tells two instances apart, not the one a user reads.
        let arg_names: Vec<String> = self
            .resolved_args
            .iter()
            .map(|a| pretty::pretty_stored_type(&ctx.program.types, a))
            .collect();
        let pretty_name = format!("{}<{}>", self.name, arg_names.join(", "));
        let origin = queries::template_origin(ctx, self.template_id);
        let fusion = fuse_entries::plan(
            ctx,
            &self.fields,
            &substituted_fields,
            &self.methods,
            &pretty_name,
            self.span,
        );
        let mint_fields = match &fusion {
            Some(plan) => plan.fields.clone(),
            None => substituted_fields,
        };
        let instance_id = mint::instance(
            ctx,
            mint::MintPlan {
                shape,
                pretty_name,
                substituted_fields: mint_fields,
                resolved_args: &self.resolved_args,
                template_id: self.template_id,
                origin,
                span: self.span,
            },
        );
        mint::Instantiated {
            template_id: self.template_id,
            instance_id,
            resolved_args: &self.resolved_args,
            rebinding: &self.rebinding,
        }
        .carry_trait_edges(ctx);
        Minted {
            instance_id,
            fusion,
        }
    }

    /// Clone each template method into the instance. The first failure aborts:
    /// skipping one would shift every later `MethodId`.
    fn clone_methods(
        &self,
        ctx: &mut LowerCtx,
        instance_id: TypeId,
    ) -> Result<ClonedMethods, MemberCloneFailed> {
        let inst = self.instantiation(instance_id);
        let mut cloned = ClonedMethods {
            ids: Vec::with_capacity(self.methods.len()),
            by_template: HashMap::with_capacity(self.methods.len()),
        };
        for &template_fid in &self.methods {
            let new_fid =
                clone_method_for_instance(ctx, template_fid, &inst).ok_or(MemberCloneFailed)?;
            cloned.by_template.insert(template_fid, new_fid);
            cloned.ids.push(new_fid);
        }
        Ok(cloned)
    }

    /// Install the field layout and method list. The fusion rewrite reads the
    /// cloned ids, so it runs before they move into the instance.
    fn install_layout(
        &self,
        ctx: &mut LowerCtx,
        minted: &Minted,
        cloned: &ClonedMethods,
    ) -> Result<(), MemberCloneFailed> {
        match &minted.fusion {
            Some(plan) => {
                if !fuse_entries::rewrite(ctx, plan, &cloned.ids) {
                    return Err(MemberCloneFailed);
                }
                fuse_entries::install_field_layout(ctx, minted.instance_id, plan);
            }
            None => table_rebuild::clone_field_layout(ctx, &self.instantiation(minted.instance_id)),
        }
        match ctx.program.types_def_mut(minted.instance_id) {
            Some(HirTypeDef::Class { methods: slot, .. })
            | Some(HirTypeDef::Struct { methods: slot, .. }) => *slot = cloned.ids.clone(),
            _ => {}
        }
        Ok(())
    }

    /// Register the instance in the tables that resolve it: teardown, handle
    /// and class-type flags, the dispatch table, the gated `when` methods.
    fn register(&self, ctx: &mut LowerCtx, instance_id: TypeId, cloned: &ClonedMethods) {
        // Read by `synth_destructors` to free each live slot of an owning `string[]`.
        for &idx in &self.owned_string_fields {
            ctx.program.owned_string_array_fields.insert(FieldSlot {
                origin: instance_id,
                index: idx,
            });
        }
        if ctx
            .program
            .stdlib_handle_classes
            .contains(&self.template_id)
        {
            ctx.program.add_stdlib_handle_class(instance_id);
        }
        if ctx.naming.sigs.class_type_ids.contains(&self.template_id) {
            ctx.naming.sigs.class_type_ids.insert(instance_id);
        }
        table_rebuild::rebuild_method_table(
            ctx,
            self.template_id,
            instance_id,
            &cloned.by_template,
        );
        // An abstract instance has no concrete argument to test a bound on.
        if !self.abstract_args {
            when_materialise::materialise(ctx, &self.instantiation(instance_id));
        }
    }
}
