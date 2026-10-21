//! Per-trait synthesis — turn a `HirTraitExport` from the
//! stdlib metadata into an in-program [`HirTypeDef::Trait`]
//! entry. Mirrors `synthesize::synthesize` for classes but skips the
//! field layout / method table plumbing (traits carry only
//! signatures; bodies live in implementing classes).
//!
//! Wired so `lower_type_ref` can resolve `User(name)` references
//! that name a stdlib trait (`Closeable`, `Channel`, …) instead
//! of pushing `stdlib_metadata_unknown_type`. Enables a user
//! compilation unit that names a stdlib trait — a `Closeable` in
//! `try-with-resources`, a `Channel` receiver — to type-check.

use axle_ast::OwnershipKind;
use axle_diagnostics::Span;
use axle_hir::stdlib_metadata::HirTypeExportKind;
use axle_hir::{naming, HirEnumVariant, HirParameter, HirTraitMethod, HirTypeDef, TypeId};

use super::free_function::with_saved_fn_counters;
use super::type_ref::{lower_type_ref, resolve_throws_names};
use crate::hir_builder::ctx::LowerCtx;

/// Synthesise the trait named `iface_name` if the stdlib
/// metadata knows about it. Returns the newly-allocated [`TypeId`]
/// on hit and `None` if no matching trait exists.
///
/// Idempotent — if `types_by_name` already has the name, the
/// existing id is returned (the name space is shared between
/// classes and traits in stdlib metadata, so a prior class
/// synthesis under the same name wins).
pub(in crate::hir_builder) fn synthesize_trait(
    ctx: &mut LowerCtx,
    iface_name: &str,
    span: Span,
) -> Option<TypeId> {
    if let Some(id) = ctx.naming.ids.lookup_type(iface_name) {
        return Some(id);
    }
    let export = ctx
        .stdlib_meta
        .find_trait_any_module(iface_name)
        .map(|(_, i)| i.clone())?;

    // Reserve the TypeId and register the name early so recursive
    // method-signature lowering can resolve self-references (an
    // trait method whose signature names the trait itself,
    // or sibling traits that mutually reference each other).
    let type_id = ctx.program.push_type(HirTypeDef::Trait {
        name: iface_name.to_string(),
        type_params: export.generic_params.clone(),
        methods: Vec::new(),
        extends: Vec::new(),
        span,
    });
    ctx.naming.ids.insert_type(iface_name.to_string(), type_id);
    // Flagged like a declared trait, so a later signature knows the name
    // denotes one and builds its application (`HirType::TraitObject`).
    ctx.naming.sigs.trait_type_ids.insert(type_id);

    // Lower each method signature, reinjecting `self` at index 0 typed
    // `User(type_id)` — `HirTraitMethodExport.params` excludes self (mirrors the
    // metadata extractor on the stdlib build side). Param ids must be
    // saved/restored, as `register` / `native_fn` do: `synthesize_trait` can run
    // mid-lowering of a real function (a user `let` whose RHS names a trait), so
    // a leak makes the next user `let` collide on `LocalId(0)`.
    let mut methods: Vec<HirTraitMethod> = Vec::with_capacity(export.methods.len());
    for m in &export.methods {
        let method = with_saved_fn_counters(ctx, |ctx| {
            // Trait method params are the contract arguments only; the receiver is
            // implicit, exactly as the local-trait lowering (`type_def::trait_def`)
            // records them. Injecting a synthetic `self` here would make the arg-count
            // check at every `recv.method()` call site expect one extra argument.
            let mut params: Vec<HirParameter> = Vec::with_capacity(m.params.len());
            for (i, p_ty) in m.params.iter().enumerate() {
                params.push(HirParameter::new(
                    ctx.alloc_param_id(),
                    naming::synthetic_arg_name(i),
                    lower_type_ref(ctx, p_ty, span),
                    OwnershipKind::default(),
                    span,
                ));
            }
            let return_type = lower_type_ref(ctx, &m.return_type, span);
            // Reuse the class-side helper: it resolves each fully-qualified throw name to a
            // `HirType::User(class_id)`, synthesising the exception class on demand and
            // pushing `stdlib_metadata_unknown_type` if neither a class nor a known type
            // matches — keeping diagnostics consistent with native `throws` methods.
            let throws = resolve_throws_names(ctx, &m.throws, span);
            HirTraitMethod {
                name: m.name.clone(),
                params,
                return_type,
                throws,
                span,
                // A defaulted stdlib trait method carries its body in the metadata
                // (`HirTraitMethodExport::default_body`); the body itself is grafted per
                // implementing class by `type_def::trait_default`, so here we only stamp
                // the flag conformance reads to accept a class that omits the method.
                has_default: m.default_body.is_some(),
            }
        });
        methods.push(method);
    }

    // Parent traits: synthesise each transitively. Names in
    // `extends` are flat (immediate first), per
    // `HirTraitExport.extends` contract. Each recursive call
    // is itself idempotent and counter-safe.
    let mut extends: Vec<TypeId> = Vec::with_capacity(export.extends.len());
    for parent in &export.extends {
        if let Some(pid) = synthesize_trait(ctx, parent, span) {
            extends.push(pid);
        }
    }

    // Back-fill the methods + extends now that every nested
    // signature is lowered.
    if let Some(HirTypeDef::Trait {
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

/// Materialise every stdlib class that directly implements `iface_name`,
/// so `trait_dispatch_rows` can build a dispatch row per concrete receiver.
/// A dispatch may be the only mention of the trait (a decorator over
/// a trait-typed field never names a concrete class), so nothing else
/// pulls the implementors in. Called from the dispatch call site to stay
/// scoped to this trait (no cascade into parents); already-registered
/// classes are a no-op via `synthesize`.
pub(in crate::hir_builder) fn synthesize_implementors(
    ctx: &mut LowerCtx,
    iface_name: &str,
    span: Span,
) {
    let implementors: Vec<String> = ctx
        .stdlib_meta
        .modules
        .iter()
        .flat_map(|m| m.hir.classes.iter())
        .filter(|c| c.implements.iter().any(|i| i == iface_name))
        .map(|c| c.name.clone())
        .collect();
    for name in implementors {
        let _ = super::synthesize(ctx, &name, span);
    }
}

/// Synthesise the `enum` named `enum_name` from the stdlib metadata's
/// type exports — registering an in-program [`HirTypeDef::Enum`] with
/// its backing type and `(variant, discriminant)` table so user code
/// can name the type, write `Enum::Variant`, and pass it to an
/// enum-typed stdlib signature. Mirrors [`synthesize_trait`] but for
/// a value type with no methods. Idempotent: a name already registered
/// returns its existing id.
pub(in crate::hir_builder) fn synthesize_enum(
    ctx: &mut LowerCtx,
    enum_name: &str,
    span: Span,
) -> Option<TypeId> {
    if let Some(id) = ctx.naming.ids.lookup_type(enum_name) {
        return Some(id);
    }
    // Global dedup by name: a stdlib enum can be reached from two scopes that
    // share no name table — a param typed `Enum` and a user `Enum::Variant` path
    // — and two `TypeId`s for one enum would then fail to match. Stdlib enum
    // names are unique, so this never conflates two distinct enums.
    if let Some((id, _)) = ctx
        .program
        .types
        .iter()
        .find(|(_, def)| matches!(def, HirTypeDef::Enum { name, .. } if name == enum_name))
    {
        let id = *id;
        ctx.naming.ids.insert_type(enum_name.to_string(), id);
        return Some(id);
    }
    let (backing_ref, raw_variants) = match ctx.stdlib_meta.find_enum_any_module(enum_name) {
        Some((_, t)) => match &t.kind {
            HirTypeExportKind::Enum { backing, variants } => (backing.clone(), variants.clone()),
            _ => return None,
        },
        None => return None,
    };
    let backing = lower_type_ref(ctx, &backing_ref, span);
    let variants: Vec<HirEnumVariant> = raw_variants
        .iter()
        .map(|(vname, disc)| HirEnumVariant {
            name: vname.clone(),
            fields: Vec::new(),
            discriminant: *disc,
            span,
        })
        .collect();
    let type_id = ctx.program.push_type(HirTypeDef::Enum {
        name: enum_name.to_string(),
        backing,
        variants,
        implements: Vec::new(),
        methods: Vec::new(),
        span,
    });
    ctx.naming.ids.insert_type(enum_name.to_string(), type_id);
    Some(type_id)
}
