//! Minting the abstract instances a carried generic stdlib class names.
//!
//! Entry: a class export whose class id is reserved. Exit: each of its
//! `abstract_instances` is an abstract instance in the program under the name
//! the stdlib build gave it (`ArrayListIterator<T0>`), so the class's fields,
//! signatures and carried bodies resolve it like any class, and the stdlib
//! build's method slots of each are returned for the slot remap.

use std::collections::HashMap;

use axle_diagnostics::Span;
use axle_hir_core::ids::TypeId;

use axle_hir_exports::{AbstractInstanceExport, HirClassExport};

use super::instantiate::{instantiated_type_id, type_name, Resolved};
use super::synthesize;
use super::type_ref::lower_type_ref;
use crate::error::SemanticError;
use crate::hir_builder::ctx::{GenericOwner, LowerCtx};

/// The stdlib build's method slot names of each abstract instance minted for a
/// class, keyed by the instance.
pub(super) type CarriedSlots = HashMap<TypeId, Vec<String>>;

/// Mint every abstract instance `export` names, in the order it lists them —
/// dependencies first — as uses of `owner`. An entry that cannot be minted has
/// reported why and is absent from the result.
pub(super) fn mint_all(
    ctx: &mut LowerCtx,
    owner: TypeId,
    export: &HirClassExport,
    span: Span,
) -> CarriedSlots {
    export
        .abstract_instances
        .iter()
        .filter_map(|entry| {
            let instance = mint(ctx, owner, entry, span)?;
            Some((instance, entry.method_slots.clone()))
        })
        .collect()
}

/// Mint one abstract instance of `entry`'s template, over its arguments.
fn mint(
    ctx: &mut LowerCtx,
    owner: TypeId,
    entry: &AbstractInstanceExport,
    span: Span,
) -> Option<TypeId> {
    let template_id = ctx
        .naming
        .ids
        .lookup_type(&entry.template)
        .or_else(|| synthesize(ctx, &entry.template, span));
    let Some(template_id) = template_id else {
        ctx.err(SemanticError::stdlib_metadata_unknown_type(
            &entry.template,
            span,
        ));
        return None;
    };
    let args = entry
        .args
        .iter()
        .map(|arg| lower_type_ref(ctx, arg, span))
        .collect();
    let application = Resolved {
        template_id,
        template_name: entry.template.clone(),
        args,
        span,
    };
    let minted = ctx.with_template_in_progress(GenericOwner::Class(owner), |ctx| {
        application.instantiate(ctx)
    });
    let instance = instantiated_type_id(&minted)?;
    // The carried bodies name the instance by this string.
    if type_name(ctx, instance).as_deref() != Some(entry.name.as_str()) {
        ctx.err(SemanticError::stdlib_metadata_unknown_type(
            &entry.name,
            span,
        ));
        return None;
    }
    Some(instance)
}
