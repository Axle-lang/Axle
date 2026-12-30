//! Per-call monomorphisation of a generic free function (`fn id<T>(…)`).
//!
//! A generic free function lowers to an abstract template that carries
//! `HirType::TypeParam` in its signature and body and is skipped by codegen
//! (`hir_analyses::template_body`). Each call infers the concrete type
//! arguments from the argument types and instantiates a specialised copy —
//! `TypeParam(i)` substituted out, fresh node ids, empty `type_params` — which
//! is pushed as an ordinary function the call dispatches to. Mirrors the class
//! instantiation path; codegen sees a normal function, no `TypeParam` (CONV-001).
//!
//! A call made from a template body with the template's own parameter infers
//! an argument that is still abstract (`describe(self.value)` inside
//! `Wrap<U>` is `describe` at `T = U`). The copy cut for it is typed in the
//! caller's parameter space and keeps its `type_params`, so it is skipped by
//! codegen exactly like a template; the instantiation that makes the caller
//! concrete re-specialises the call through [`super::respecialise`].

use std::collections::HashSet;
use std::mem;

use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::ty::HirType;

use axle_hir::expr::HirExpr;
use axle_hir::program::HirFunction;

use super::body_subst::BodySubstituter;
use super::rebinding::Rebinding;
use super::subst::substitute;
use super::{match_type_fold, respecialise};
use crate::error::SemanticError;
use crate::hir_builder::ctx::{GenericOwner, InstantiationKey, LowerCtx};

/// Monomorphise a call to the generic free function `template_fid`: infer the
/// concrete type arguments from `hir_args`, then return the specialised
/// `FunctionId` to dispatch to. `None` means inference failed — a diagnostic
/// (E0603) was raised and the caller should produce an error node.
pub(in crate::hir_builder) fn monomorphise_call(
    ctx: &mut LowerCtx,
    template_fid: FunctionId,
    hir_args: &[HirExpr],
    explicit: Option<&[HirType]>,
    span: Span,
) -> Option<FunctionId> {
    let template = ctx.program.function(template_fid);
    let arity = template.type_params.len();
    // A turbofish `f<T>(…)` pins the type arguments directly; otherwise infer
    // them from the value arguments (and report E0603 if a parameter is left
    // undetermined — e.g. `T` appears only in the body).
    let concrete = match explicit {
        Some(args) if args.len() == arity => args.to_vec(),
        _ => {
            let Some(concrete) = infer_type_args(template, hir_args, arity) else {
                let name = template.name.clone();
                ctx.err(SemanticError::cannot_infer_type_args(&name, span));
                return None;
            };
            concrete
        }
    };
    // The copy would be typed over an abstract instance whose bodies are never
    // emitted, and re-cutting it per instantiation of the calling class would
    // have to rebind it too; the call is refused rather than miscompiled.
    if concrete.iter().any(|arg| names_abstract_instance(ctx, arg)) {
        let name = ctx.program.function(template_fid).name.clone();
        ctx.err(SemanticError::generic_call_on_open_class_argument(
            &name, span,
        ));
        return None;
    }
    Some(instantiate(ctx, template_fid, &concrete, span))
}

/// Whether `ty` names a class that is an abstract instance — a generic class
/// applied to a type parameter of the class being lowered.
fn names_abstract_instance(ctx: &LowerCtx, ty: &HirType) -> bool {
    let mut classes = HashSet::new();
    ty.collect_class_ids(&mut classes);
    classes
        .into_iter()
        .any(|id| ctx.program.class_is_abstract_instance(id))
}

/// Solve each type parameter from the call arguments. Returns `None` when any
/// parameter is left undetermined (e.g. it appears only in the return type).
fn infer_type_args(template: &HirFunction, args: &[HirExpr], arity: usize) -> Option<Vec<HirType>> {
    let mut solved: Vec<Option<HirType>> = vec![None; arity];
    for (p, a) in template.params.iter().zip(args.iter()) {
        unify(&p.ty, &a.ty, &mut solved);
    }
    solved.into_iter().collect()
}

/// Match a parameter type against an argument type, binding any `TypeParam`
/// it pins. First binding wins. Peels matching wrapper pairs so `T[]`-style
/// signatures still infer through the wrapper.
fn unify(param: &HirType, arg: &HirType, solved: &mut [Option<HirType>]) {
    match (param, arg) {
        (HirType::TypeParam(i), _) => {
            if let Some(slot @ None) = solved.get_mut(i.index()) {
                *slot = Some(arg.clone());
            }
        }
        (HirType::HeapOwned(p), HirType::HeapOwned(a))
        | (HirType::Nullable(p), HirType::Nullable(a)) => unify(p, a, solved),
        _ => {}
    }
}

/// Clone `template_fid`, substitute `concrete` for its type parameters, and
/// push the specialised function (cached per concrete-argument tuple).
///
/// `concrete` may still name a type parameter — the call sits in a template
/// body. The copy is then an abstract specialisation: typed in the caller's
/// parameter space, kept out of codegen by its retained `type_params`, and
/// re-specialised by [`super::respecialise`] when the caller is
/// instantiated. A `template_fid` that is itself such a copy is specialised
/// the same way, which is how the second cut reaches a concrete body.
pub(super) fn instantiate(
    ctx: &mut LowerCtx,
    template_fid: FunctionId,
    concrete: &[HirType],
    span: Span,
) -> FunctionId {
    let key = (template_fid, InstantiationKey::of(concrete));
    if let Some(fid) = ctx.generics.cached_free_fn(&key) {
        return fid;
    }
    let abstract_args = concrete.iter().any(HirType::contains_type_param);
    let mut f = ctx.program.function(template_fid).clone();
    let rebinding =
        Rebinding::of_template(ctx, GenericOwner::Function(template_fid), concrete, span);
    for p in &mut f.params {
        p.ty = rebinding.ty(&substitute(&p.ty, concrete));
    }
    f.return_type = rebinding.ty(&substitute(&f.return_type, concrete));

    // Substitute the body's carried types and re-allocate its node ids. A free
    // function has no template class to remap, so `template_id == instance_id`
    // makes the `User(id)` remap an identity (it only rewrites `User(that id)`
    // to itself) — leaving a pure `TypeParam → concrete` walk.
    let identity = ctx
        .program
        .types
        .first()
        .map(|(id, _)| *id)
        .unwrap_or_else(|| TypeId::new(1));
    let failures = ctx.with_node_ids(|ids| {
        let mut subst = BodySubstituter {
            args: concrete,
            template_id: identity,
            instance_id: identity,
            rebinding: &rebinding,
            ids: &mut *ids,
            failures: Vec::new(),
        };
        subst.run(&mut f.body);
        for l in &mut f.locals {
            l.ty = subst.rewrite_ty(&l.ty);
        }
        mem::take(&mut subst.failures)
    });

    // An abstract instance keeps its type params and is skipped like the
    // template (no LLVM type to take). The **locals** are asked too, not only
    // the signature: a still-abstract local is the hole a deferred `match type`
    // is reached through, and emitting it hands codegen a `MatchType`.
    let still_abstract = abstract_args
        || f.params.iter().any(|p| p.ty.contains_type_param())
        || f.return_type.contains_type_param()
        || f.locals.iter().any(|l| l.ty.contains_type_param());
    if !still_abstract {
        f.type_params = Vec::new();
    }
    f.link_symbol = None;
    f.name = format!("{}$mono{}", f.name, ctx.generics.free_fn_count());
    let fid = ctx.program.push_function(f);
    if still_abstract {
        rebinding.carry_uses(ctx, GenericOwner::Function(template_fid), fid);
    }
    // Cached before the body is walked below: a generic function that calls
    // itself re-specialises through this same key, and the walk must find it.
    ctx.generics.remember_free_fn(key, fid);

    // A concrete body may still call a generic function it was handed an
    // abstract argument for at lowering; those calls are cut to the concrete
    // copy now that the argument types are known. The body is taken out of
    // the table for the walk, which pushes the copies it cuts.
    if !abstract_args {
        let body = ctx
            .program
            .functions
            .get_mut(fid.index())
            .map(|func| mem::take(&mut func.body));
        if let Some(mut body) = body {
            respecialise::run(ctx, &mut body, concrete);
            if let Some(func) = ctx.program.functions.get_mut(fid.index()) {
                func.body = body;
            }
        }
    }

    // A `match type` in the body that selected an `unsupported` arm or fell
    // through at this instantiation is a sema error, not a codegen leak.
    match_type_fold::emit_match_type_failures(ctx, failures);
    fid
}
