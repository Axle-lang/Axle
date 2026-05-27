//! Per-interface synthesis — turn a `HirInterfaceExport` from the
//! stdlib metadata into an in-program [`HirTypeDef::Interface`]
//! entry. Mirrors `synthesize::synthesize` for classes but skips the
//! field layout / method table plumbing (interfaces carry only
//! signatures; bodies live in implementing classes).
//!
//! Wired so `lower_type_ref` can resolve `User(name)` references
//! that name a stdlib interface (`Runnable`, `Closeable`, …) instead
//! of pushing `stdlib_metadata_unknown_type`. Enables stdlib
//! functions taking an interface receiver (e.g.
//! `ThreadPoolExecutor.execute(Runnable)`) to type-check in user
//! compilation units.

use super::free_function::with_saved_fn_counters;
use super::type_ref::{lower_type_ref, resolve_throws_names};
use crate::hir_builder::ctx::LowerCtx;
use axle_diagnostics::Span;
use axle_hir::{HirInterfaceMethod, HirParameter, HirType, HirTypeDef, TypeId};

/// Synthesise the interface named `iface_name` if the stdlib
/// metadata knows about it. Returns the newly-allocated [`TypeId`]
/// on hit and `None` if no matching interface exists.
///
/// Idempotent — if `types_by_name` already has the name, the
/// existing id is returned (the name space is shared between
/// classes and interfaces in stdlib metadata, so a prior class
/// synthesis under the same name wins).
pub(in crate::hir_builder) fn synthesize_interface(
    ctx: &mut LowerCtx,
    iface_name: &str,
    span: Span,
) -> Option<TypeId> {
    if let Some(id) = ctx.naming.ids.lookup_type(iface_name) {
        return Some(id);
    }
    let export = ctx
        .stdlib_meta
        .find_interface_any_module(iface_name)
        .map(|(_, i)| i.clone())?;

    // Reserve the TypeId and register the name early so recursive
    // method-signature lowering can resolve self-references (an
    // interface method whose signature names the interface itself,
    // or sibling interfaces that mutually reference each other).
    let type_id = ctx.program.push_type(HirTypeDef::Interface {
        name: iface_name.to_string(),
        methods: Vec::new(),
        extends: Vec::new(),
        span,
    });
    ctx.naming.ids.insert_type(iface_name.to_string(), type_id);

    // Lower each method signature. `self` is reinjected at index 0
    // typed as `User(type_id)` — `HirInterfaceMethodExport.params`
    // excludes self (mirrors the metadata extractor on the stdlib
    // build side).
    //
    // `synthesize_interface` can run mid-lowering of a real
    // function (a user `let` whose RHS's type names an interface),
    // so each method's param-id allocation must save/restore the
    // caller's `next_param_id` / `next_local_id` — otherwise param
    // ids leak into the enclosing function and the next user `let`
    // collides on `LocalId(0)`. Same shape as
    // `register::register_synthetic_ctor` and
    // `native_fn::synthesise_native_fn`.
    let mut methods: Vec<HirInterfaceMethod> = Vec::with_capacity(export.methods.len());
    for m in &export.methods {
        let method = with_saved_fn_counters(ctx, |ctx| {
            let mut params: Vec<HirParameter> = Vec::with_capacity(m.params.len() + 1);
            params.push(HirParameter {
                id: ctx.alloc_param_id(),
                name: axle_hir::naming::SELF_PARAM_NAME.to_string(),
                ty: HirType::User(type_id),
                ownership: axle_ast::OwnershipKind::Borrowed,
                span,
                noalias: false,
                slot_class: axle_hir::SlotClass::default(),
                abi_attrs: axle_hir::ParamAbiAttrs::default(),
            });
            for (i, p_ty) in m.params.iter().enumerate() {
                params.push(HirParameter {
                    id: ctx.alloc_param_id(),
                    name: axle_hir::naming::synthetic_arg_name(i),
                    ty: lower_type_ref(ctx, p_ty, span),
                    ownership: axle_ast::OwnershipKind::default(),
                    span,
                    noalias: false,
                    slot_class: axle_hir::SlotClass::default(),
                    abi_attrs: axle_hir::ParamAbiAttrs::default(),
                });
            }
            let return_type = lower_type_ref(ctx, &m.return_type, span);
            // Reuse the class-side helper: it resolves each fully-
            // qualified throw name to a `HirType::User(class_id)`,
            // synthesising the exception class on demand and
            // pushing `stdlib_metadata_unknown_type` if neither a
            // class nor a known type matches — keeping diagnostics
            // consistent with native methods carrying `throws`.
            let throws = resolve_throws_names(ctx, &m.throws, span);
            HirInterfaceMethod {
                name: m.name.clone(),
                params,
                return_type,
                throws,
                span,
            }
        });
        methods.push(method);
    }

    // Parent interfaces: synthesise each transitively. Names in
    // `extends` are flat (immediate first), per
    // `HirInterfaceExport.extends` contract. Each recursive call
    // is itself idempotent and counter-safe.
    let mut extends: Vec<TypeId> = Vec::with_capacity(export.extends.len());
    for parent in &export.extends {
        if let Some(pid) = synthesize_interface(ctx, parent, span) {
            extends.push(pid);
        }
    }

    // Back-fill the methods + extends now that every nested
    // signature is lowered.
    if let Some(HirTypeDef::Interface {
        methods: m_slot,
        extends: e_slot,
        ..
    }) = ctx.program.types_def_mut(type_id)
    {
        *m_slot = methods;
        *e_slot = extends;
    }

    Some(type_id)
}
