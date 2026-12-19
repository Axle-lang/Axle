//! `when T is Bound` conditional-method materialisation.
//!
//! Invoked from `try_instantiate_inner` once a concrete `Class<Arg…>`
//! instance exists and its base method table is rebuilt. For each gated
//! method template recorded on
//! [`axle_hir::program::HirProgram::class_when_methods`] for this template class,
//! the concrete argument at the gated parameter is tested against the
//! block's bounds (the same predicate the class-level `<T : Bound>` check
//! uses — [`super::bounds::satisfies`]). When every bound holds, the
//! template is cloned into a substituted instance method
//! ([`super::clone_method_for_instance`]) and appended to the instance's
//! `HirTypeDef::Class.methods` list plus its dispatch table, so an ordinary
//! `obj.method(…)` call resolves it. A non-satisfying group is left out, so
//! the call stays an ordinary `E0015`.
//!
//! Codegen is unchanged: the materialised method is an instance method of a
//! fully-substituted class, indistinguishable from a declared one (CONV-001).

use axle_hir_core::ids::{MethodId, TypeId};

use axle_ast::declaration::Visibility;
use axle_hir::program::HirTypeDef;

use super::bounds;
use super::method_clone::{clone_method_for_instance, Instantiation};
use crate::hir_builder::ctx::{LowerCtx, MethodEntry};

/// One gated method satisfied by this instantiation: its template
/// `FunctionId` and the source name the materialised clone is keyed under.
struct Satisfied {
    template_fid: axle_hir_core::ids::FunctionId,
    short_name: String,
}

/// Materialise every gated method of `inst`'s template class whose bound is
/// satisfied by the concrete type argument at its gated parameter.
pub(super) fn materialise(ctx: &mut LowerCtx, inst: &Instantiation<'_>) {
    let satisfied = collect_satisfied(ctx, inst);
    for s in satisfied {
        // A materialised clone reaches exactly as far as the template it was
        // cut from; the template's own table entry is where that is recorded.
        let template_sight = ctx
            .naming
            .sigs
            .method_overloads(inst.template_id, &s.short_name)
            .and_then(|entries| entries.first())
            .map(|e| (e.visibility, e.declared_in));
        let Some(new_fid) = clone_method_for_instance(ctx, s.template_fid, inst) else {
            continue;
        };
        let Some(method_idx) = append_instance_method(ctx, inst.instance_id, new_fid) else {
            continue;
        };
        ctx.naming
            .sigs
            .method_tables
            .entry(inst.instance_id)
            .or_default()
            .entry(s.short_name)
            .or_default()
            .push(MethodEntry {
                method: MethodId::new(method_idx),
                function: new_fid,
                visibility: template_sight.map(|(v, _)| v).unwrap_or(Visibility::Public),
                declared_in: template_sight.map(|(_, m)| m).unwrap_or(ctx.current_module),
            });
    }
}

/// Gather the gated methods of `inst`'s template whose bounds hold for the
/// concrete arguments. Snapshots the matching templates up front so the
/// shared borrow of `ctx.program.class_when_methods` is released before the
/// per-method bound check (which borrows `ctx` too).
fn collect_satisfied(ctx: &LowerCtx, inst: &Instantiation<'_>) -> Vec<Satisfied> {
    let candidates: Vec<(axle_hir_core::ids::FunctionId, usize, Vec<TypeId>, String)> = ctx
        .program
        .class_when_methods
        .iter()
        .filter(|wm| wm.class_id == inst.template_id)
        .map(|wm| {
            (
                wm.function,
                wm.param_idx,
                wm.bound_trait_ids.clone(),
                wm.short_name.clone(),
            )
        })
        .collect();
    candidates
        .into_iter()
        .filter_map(|(template_fid, param_idx, bounds, short_name)| {
            let arg = inst.resolved_args.get(param_idx)?;
            bounds
                .iter()
                .all(|&b| bounds::satisfies(ctx, arg, b))
                .then_some(Satisfied {
                    template_fid,
                    short_name,
                })
        })
        .collect()
}

/// Append `fid` to the instance class's method list, returning its index —
/// the `MethodId` codegen uses to index `class_defs[instance].methods`. The
/// instance is always a class here (the caller just built it); `None` on the
/// degenerate "not a class" arm so the caller skips registering a bogus
/// `MethodId::new(0)` (which would alias method slot 0) into `method_tables`.
fn append_instance_method(
    ctx: &mut LowerCtx,
    instance_id: TypeId,
    fid: axle_hir_core::ids::FunctionId,
) -> Option<u32> {
    if let Some(HirTypeDef::Class { methods, .. }) = ctx.program.types_def_mut(instance_id) {
        let idx = methods.len() as u32;
        methods.push(fid);
        return Some(idx);
    }
    None
}
