//! Rebinding of a template's abstract instances onto the concrete instances one
//! instantiation resolves them to.
//!
//! `Wrapper<T>` written inside `Box<T>` is an abstract instance: a real class,
//! typed in `Box`'s parameter space, so the body that names it type-checks
//! against `Wrapper`'s substituted members. It has no layout and no emitted
//! body. `Box<i32>` is not that body with `T` replaced — the instance it names
//! must itself become `Wrapper<i32>`.
//!
//! Entry: a template and the arguments of the instantiation being minted.
//! Exit: a [`Rebinding`] answering, for every abstract instance the template
//! names, the concrete instance, and for each of its functions the function at
//! the same slot of the concrete one. An instance and its abstract counterpart
//! are cut from the same template, so a method keeps its position, and with it
//! the `MethodId` and field index the body already carries.
//!
//! When the arguments are themselves abstract (`Mid<T>` applied inside
//! `Outer<T>`), the "concrete" instances are abstract ones in the caller's
//! parameter space; the same walk produces them.

use std::collections::HashMap;

use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::ty::HirType;

use axle_hir::program::HirTypeDef;

use super::subst::{map_user_ids, substitute};
use super::{instantiated_type_id, type_name, Resolved};
use crate::error::SemanticError;
use crate::hir_builder::ctx::{GenericOwner, LowerCtx};

/// The concrete counterpart of each abstract class and function an
/// instantiation's template names. Empty for a template that names none.
#[derive(Default)]
pub(super) struct Rebinding {
    classes: HashMap<TypeId, TypeId>,
    functions: HashMap<FunctionId, FunctionId>,
}

/// An abstract instance read back as the application it stands for.
struct Application {
    template: TypeId,
    template_name: String,
    open_args: Vec<HirType>,
    methods: Vec<FunctionId>,
}

impl Rebinding {
    /// Resolve every abstract instance `template` names under `args`,
    /// instantiating the concrete instance each one stands for.
    pub(super) fn of_template(
        ctx: &mut LowerCtx,
        template: GenericOwner,
        args: &[HirType],
        span: Span,
    ) -> Self {
        // An intended copy: each bind instantiates, which writes
        // `ctx.generics` while the list is read.
        let abstract_instances = ctx.generics.abstract_uses_of(template).to_vec();
        let mut rebinding = Self::default();
        for abstract_instance in abstract_instances {
            rebinding.bind(ctx, abstract_instance, args, span);
        }
        rebinding
    }

    /// Record what the uses of `template` became as the uses of `copy`, a
    /// specialisation of it that still names type parameters: the next cut
    /// starts from the copy and has to rebind the same instances.
    pub(super) fn carry_uses(&self, ctx: &mut LowerCtx, template: GenericOwner, copy: FunctionId) {
        let uses: Vec<TypeId> = ctx
            .generics
            .abstract_uses_of(template)
            .iter()
            .map(|used| self.class(*used))
            .collect();
        for used in uses {
            ctx.generics
                .note_abstract_use_of(GenericOwner::Function(copy), used);
        }
    }

    /// `ty` with every abstract instance it names replaced by its counterpart.
    pub(super) fn ty(&self, ty: &HirType) -> HirType {
        map_user_ids(ty, &|id| self.class(id))
    }

    /// The counterpart of class `id`, or `id` when it is not abstract here.
    pub(super) fn class(&self, id: TypeId) -> TypeId {
        match self.classes.get(&id) {
            Some(counterpart) => *counterpart,
            None => id,
        }
    }

    /// The counterpart of function `fid`, or `fid` when it is not abstract here.
    pub(super) fn function(&self, fid: FunctionId) -> FunctionId {
        match self.functions.get(&fid) {
            Some(counterpart) => *counterpart,
            None => fid,
        }
    }

    /// Instantiate the application `abstract_instance` stands for under `args`
    /// and record the class and function pairs.
    ///
    /// The instance's arguments are substituted and rebound in one step: an
    /// argument that is itself an abstract instance was bound before this one
    /// (see `GenericsCtx::abstract_uses`), so rebinding the substituted
    /// argument reaches its counterpart.
    fn bind(
        &mut self,
        ctx: &mut LowerCtx,
        abstract_instance: TypeId,
        args: &[HirType],
        span: Span,
    ) {
        let Some(application) = Application::read(ctx, abstract_instance) else {
            return;
        };
        let applied_args: Vec<HirType> = application
            .open_args
            .iter()
            .map(|arg| self.ty(&substitute(arg, args)))
            .collect();
        let still_open = applied_args.iter().any(|a| ctx.program.type_is_abstract(a));
        let args_open = args.iter().any(|a| ctx.program.type_is_abstract(a));
        if still_open && !args_open {
            // Every abstract argument was bound before this one, so a concrete
            // instantiation cannot leave one behind; refusing here keeps an
            // unbound one from reaching codegen as an undefined symbol.
            ctx.errors.push(SemanticError::instantiation_shape_invalid(
                &application.template_name,
                span,
            ));
            return;
        }
        let instance = Resolved {
            template_id: application.template,
            template_name: application.template_name,
            args: applied_args,
            span,
        }
        .instantiate(ctx);
        let Some(concrete) = instantiated_type_id(&instance) else {
            return;
        };
        let Some(HirTypeDef::Class {
            methods: concrete_methods,
            ..
        }) = ctx.program.try_type_def(concrete)
        else {
            return;
        };
        self.functions.extend(
            application
                .methods
                .into_iter()
                .zip(concrete_methods.iter().copied()),
        );
        self.classes.insert(abstract_instance, concrete);
    }
}

impl Application {
    /// The application `instance` stands for, or `None` when it is not a
    /// class cut from a named template.
    fn read(ctx: &LowerCtx, instance: TypeId) -> Option<Self> {
        let def = ctx.program.try_type_def(instance)?;
        match def {
            // Intended copies: the definition is borrowed from `ctx.program`,
            // which instantiating mutates.
            HirTypeDef::Class {
                template_id: Some(template),
                type_args,
                methods,
                ..
            } => Some(Self {
                template: *template,
                template_name: type_name(ctx, *template)?,
                open_args: type_args.clone(),
                methods: methods.clone(),
            }),
            _ => None,
        }
    }
}
