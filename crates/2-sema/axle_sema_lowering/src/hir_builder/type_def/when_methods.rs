//! `when T is Bound { fn … }` conditional-method group lowering.
//!
//! Pass 3 entry point invoked from `pre_passes::lower_decls::on_class`, inside
//! the class's type-parameter scope. Each gated method is lowered exactly
//! like an ordinary class method (`function::convert_method`), but the
//! resulting template `FunctionId` is recorded on
//! [`axle_hir::program::HirProgram::class_when_methods`] instead of the class's own
//! method table — so the call resolver cannot reach it until an
//! instantiation materialises a substituted clone (see
//! `stdlib_class::instantiate::when_materialise`).
//!
//! Entry invariant: `id` is the template class's `TypeId` and the class's
//! type-param names are already in scope. Exit invariant: one
//! [`axle_hir::program::WhenMethod`] per gated method, with its gating predicate
//! (`param_idx` + resolved `bound_trait_ids`) resolved; the class's own
//! method table and `GenericsCtx::param_bounds` entry are left as they were.

use axle_diagnostics::Span;
use axle_hir_core::ids::TypeId;
use axle_hir_core::positions::TypeParamIndex;

use axle_ast::declaration::{ClassDecl, WhenBlock};
use axle_hir::program::WhenMethod;

use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::function::{self, MethodCtx};

/// A `when` block resolved against the enclosing class: its gated parameter
/// index plus the bound trait ids it requires. Borrows the AST block so its
/// methods can be lowered after the predicate is resolved.
struct ResolvedWhen<'a> {
    param_idx: TypeParamIndex,
    bound_trait_ids: Vec<TypeId>,
    block: &'a WhenBlock,
}

/// Lower every `when T is Bound { … }` group of `c` into template methods
/// recorded on `ctx.program.class_when_methods`. No-op for a class with no
/// gated group.
pub(in crate::hir_builder) fn lower_when_methods(
    ctx: &mut LowerCtx,
    c: &ClassDecl,
    id: TypeId,
    span: Span,
) {
    if c.when_blocks.is_empty() {
        return;
    }
    let resolved: Vec<ResolvedWhen> = c
        .when_blocks
        .iter()
        .filter_map(|wb| resolve_block(ctx, c, wb))
        .collect();
    if resolved.is_empty() {
        return;
    }

    // Expose each gated bound on the class's param-bound table for the duration of
    // template lowering, so a gated body calling a bound trait method on `x : T`
    // type-checks. Scoped here only: the class carries no such bound, so a later
    // violating `Class<Arg>` still instantiates — the gate suppresses the method, not the class.
    let saved = ctx.generics.param_bounds.get(&id).cloned();
    install_gated_bounds(ctx, id, c.generic_params.len(), &resolved, &saved);

    for rw in &resolved {
        for fd in &rw.block.methods {
            let hf = function::convert_method(
                ctx,
                &MethodCtx {
                    class_name: &c.name,
                    class_type_id: id,
                },
                fd,
                span,
            );
            let function = ctx.program.push_function(hf);
            ctx.program.class_when_methods.push(WhenMethod {
                class_id: id,
                function,
                param_idx: rw.param_idx,
                bound_trait_ids: rw.bound_trait_ids.clone(),
                short_name: fd.name.clone(),
            });
        }
    }

    match saved {
        Some(prev) => {
            ctx.generics.param_bounds.insert(id, prev);
        }
        None => {
            ctx.generics.param_bounds.remove(&id);
        }
    }
}

/// Resolve one `when` block: map its gated type-parameter name to the
/// class's generic-parameter index and each bound name to a trait `TypeId`.
/// An unknown gated parameter or bound is reported (E0014) and the block is
/// dropped — a gate whose predicate cannot be resolved must never be
/// silently treated as satisfied.
fn resolve_block<'a>(
    ctx: &mut LowerCtx,
    c: &ClassDecl,
    wb: &'a WhenBlock,
) -> Option<ResolvedWhen<'a>> {
    let Some(param_idx) = c
        .generic_params
        .iter()
        .position(|p| p.name == wb.type_param)
        .map(TypeParamIndex::at)
    else {
        let unknown = ctx.naming.ids.undefined_type(&wb.type_param, wb.span);
        ctx.err(unknown);
        return None;
    };
    let mut bound_trait_ids = Vec::with_capacity(wb.bounds.len());
    let mut all_resolved = true;
    for b in &wb.bounds {
        match ctx.naming.ids.lookup_type(b) {
            Some(tid) => bound_trait_ids.push(tid),
            None => {
                let unknown = ctx.naming.ids.undefined_type(b, wb.span);
                ctx.err(unknown);
                all_resolved = false;
            }
        }
    }
    if !all_resolved {
        return None;
    }
    Some(ResolvedWhen {
        param_idx,
        bound_trait_ids,
        block: wb,
    })
}

/// Merge every gated block's bounds into `GenericsCtx::param_bounds[id]` for the
/// duration of template lowering, starting from the saved entry (or a fresh
/// zero-filled table sized to the class's parameter list).
fn install_gated_bounds(
    ctx: &mut LowerCtx,
    id: TypeId,
    param_count: usize,
    resolved: &[ResolvedWhen<'_>],
    saved: &Option<Vec<Vec<TypeId>>>,
) {
    let mut augmented = saved.clone().unwrap_or_default();
    if augmented.len() < param_count {
        augmented.resize(param_count, Vec::new());
    }
    for rw in resolved {
        if let Some(slot) = augmented.get_mut(rw.param_idx.index()) {
            slot.extend(rw.bound_trait_ids.iter().copied());
        }
    }
    ctx.generics.param_bounds.insert(id, augmented);
}
