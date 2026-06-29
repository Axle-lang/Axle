//! Generic-instantiation bound check: every concrete type argument must
//! satisfy its parameter's declared trait bounds, else E0601 at the
//! instantiation site (`class Cache<K: Hashable, V>` rejects a
//! non-Hashable `K`). The resolved bounds live on
//! `LowerCtx::class_param_bounds`, populated by class lowering.

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use axle_diagnostics::Span;
use axle_hir::{HirType, TypeId};

/// Underlying class `TypeId` of a concrete type argument, unwrapping every
/// memory-tier wrapper through the canonical [`HirType::peel_class_id`]
/// reducer — the same one `mono_dimension_in` uses, so a nested wrapper
/// (`Shared<Point>` = `HeapShared<HeapOwned<User>>`) resolves identically
/// on both paths. `None` for a primitive / composite — which satisfies a
/// bound only through the trait's `impl Self` table, checked separately.
fn arg_class_id(ty: &HirType) -> Option<TypeId> {
    ty.peel_class_id()
}

/// Verify each concrete argument satisfies its parameter's bounds. Pushes
/// E0601 and returns `false` on the first violation; `true` when every
/// bound holds (or the template declares none).
pub(super) fn verify(
    ctx: &mut LowerCtx,
    template_id: TypeId,
    args: &[HirType],
    span: Span,
) -> bool {
    let Some(param_bounds) = ctx.class_param_bounds.get(&template_id).cloned() else {
        return true;
    };
    for (i, bounds) in param_bounds.iter().enumerate() {
        let Some(arg) = args.get(i) else { continue };
        for &bound in bounds {
            if !satisfies(ctx, arg, bound) {
                let arg_name = ctx.pretty_type(arg);
                let trait_name = ctx.pretty_type_id(bound);
                ctx.errors.push(SemanticError::trait_bound_not_satisfied(
                    &arg_name,
                    &trait_name,
                    span,
                ));
                return false;
            }
            graft_structural_impl(ctx, arg, bound);
        }
    }
    true
}

/// When a class argument satisfies `bound` only *structurally* (its method
/// shapes match the contract, but it never wrote `implements Bound`), record
/// the implicit `implements` so `hir_analyses::trait_vtables` builds a
/// `(bound, class)` dispatch row for it. Without this a bounded call lowered
/// to `HirCallTarget::TraitMethod` reaches codegen with no row for the
/// receiver's `__type_id` and aborts at the dispatch's default arm — the
/// satisfaction predicate accepting a class the vtable build can't dispatch.
///
/// Restricted to a class that provides a real body for *every* contract
/// method (`class_provides_all_trait_methods`): a structural class relying on
/// a trait default would get a short row (the default graft is keyed on
/// declared implementers), so it is left to satisfy the bound without a graft
/// rather than produce an incomplete row.
fn graft_structural_impl(ctx: &mut LowerCtx, arg: &HirType, bound: TypeId) {
    let Some(class_id) = arg_class_id(arg) else {
        return;
    };
    // Already a declared implementor (directly or through a base) — the row
    // builds from the declared `traits` list; nothing to add.
    if axle_hir::program::class_implements(&ctx.program.types, class_id, bound) {
        return;
    }
    if !crate::hir_checks::trait_conformance::class_provides_all_trait_methods(
        &ctx.program,
        class_id,
        bound,
    ) {
        return;
    }
    if let Some((_, axle_hir::HirTypeDef::Class { traits, .. })) =
        ctx.program.types.get_mut(class_id.0 as usize)
    {
        if !traits.contains(&bound) {
            traits.push(bound);
        }
    }
}

/// Does concrete type `arg` satisfy trait `bound`? A type satisfies a bound
/// three ways, any of which is enough:
///
/// - **`implements`** — a class that declares (transitively) `implements
///   Bound`.
/// - **`impl Self`** — `arg` is one of the exact types the trait's `impl
///   Self` table covers; this is how a primitive (`i32`) satisfies a bound.
/// - **structural** — a class whose method shape matches the trait contract,
///   even without an explicit `implements`.
///
/// Shared by the class-level bound check ([`verify`]) and the conditional
/// `when T : Bound` materialisation gate so both decide bound satisfaction
/// identically.
pub(super) fn satisfies(ctx: &LowerCtx, arg: &HirType, bound: TypeId) -> bool {
    let arg_class = arg_class_id(arg);
    let by_impl = arg_class
        .map(|c| axle_hir::program::class_implements(&ctx.program.types, c, bound))
        .unwrap_or(false);
    let by_impl_self = ctx
        .trait_impl_self
        .get(&bound)
        .is_some_and(|tys| tys.iter().any(|t| t == arg));
    let by_struct = arg_class.is_some_and(|c| {
        crate::hir_checks::trait_conformance::class_satisfies_trait(&ctx.program, c, bound)
    });
    by_impl || by_impl_self || by_struct
}
