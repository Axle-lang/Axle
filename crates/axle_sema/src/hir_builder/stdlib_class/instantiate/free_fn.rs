//! Per-call monomorphisation of a generic free function (`fn id<T>(…)`).
//!
//! A generic free function lowers to an abstract template that carries
//! `HirType::TypeParam` in its signature and body and is skipped by codegen
//! (`hir_analyses::template_body`). Each call infers the concrete type
//! arguments from the argument types and instantiates a specialised copy —
//! `TypeParam(i)` substituted out, fresh node ids, empty `type_params` — which
//! is pushed as an ordinary function the call dispatches to. Mirrors the class
//! instantiation path; codegen sees a normal function, no `TypeParam` (CONV-001).

use super::body_subst::BodySubstituter;
use super::match_type_fold::MatchTypeInstFailure;
use super::subst::substitute;
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use axle_diagnostics::Span;
use axle_hir::visitor::HirVisitMut;
use axle_hir::{FunctionId, HirExpr, HirFunction, HirType, NodeIdAllocator};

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
    Some(instantiate(ctx, template_fid, &concrete))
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
            let i = *i as usize;
            if let Some(slot @ None) = solved.get_mut(i) {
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
fn instantiate(ctx: &mut LowerCtx, template_fid: FunctionId, concrete: &[HirType]) -> FunctionId {
    let key = (template_fid, format!("{concrete:?}"));
    if let Some(&fid) = ctx.free_fn_instances.get(&key) {
        return fid;
    }
    let mut f = ctx.program.function(template_fid).clone();
    for p in &mut f.params {
        p.ty = substitute(&p.ty, concrete);
    }
    f.return_type = substitute(&f.return_type, concrete);

    // Substitute the body's carried types and re-allocate its node ids. A free
    // function has no template class to remap, so `template_id == instance_id`
    // makes the `User(id)` remap an identity (it only rewrites `User(that id)`
    // to itself) — leaving a pure `TypeParam → concrete` walk.
    let identity = ctx
        .program
        .types
        .first()
        .map(|(id, _)| *id)
        .unwrap_or_else(|| axle_hir::TypeId::new(1));
    let mut ids = NodeIdAllocator::new(ctx.next_hir_node_id());
    let mut subst = BodySubstituter {
        args: concrete,
        template_id: identity,
        instance_id: identity,
        ids: &mut ids,
        failures: Vec::new(),
    };
    subst.visit_block(&mut f.body);
    for l in &mut f.locals {
        l.ty = subst.rewrite_ty(&l.ty);
    }
    let failures = std::mem::take(&mut subst.failures);
    let next_id = ids.high_water();
    ctx.program.next_node_id = next_id;
    ctx.set_next_hir_node_id(next_id);

    // The specialised copy is a concrete instance: no type params (so codegen
    // emits it), a fresh unique symbol, no `@link_name`.
    f.type_params = Vec::new();
    f.link_name = None;
    f.name = format!("{}$mono{}", f.name, ctx.free_fn_instances.len());
    let fid = ctx.program.push_function(f);
    ctx.free_fn_instances.insert(key, fid);

    // A `match type` in the body that selected an `unsupported` arm or fell
    // through at this instantiation is a sema error, not a codegen leak.
    for failure in failures {
        match failure {
            MatchTypeInstFailure::Unsupported { msg, span } => {
                ctx.err(SemanticError::match_type_unsupported(&msg, span));
            }
            MatchTypeInstFailure::NonExhaustive { scrutinee, span } => {
                let pretty = ctx.pretty_type(&scrutinee);
                ctx.err(SemanticError::match_not_exhaustive(&pretty, span));
            }
        }
    }
    fid
}
