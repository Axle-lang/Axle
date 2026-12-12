//! Signature-help popup for calls dispatched through a trait-typed receiver.
//!
//! A [`HirCallTarget::TraitMethod`] has no backing [`HirFunction`] body —
//! the concrete implementation is selected at runtime via the vtable.  The
//! parameter list, return type, and throws set are known at compile time from
//! the [`HirTraitMethod`] contract, so the popup is built from there rather
//! than from a resolved `HirFunction`.

use tower_lsp::lsp_types::{
    ParameterInformation, ParameterLabel, SignatureHelp, SignatureInformation,
};

use axle_hir_core::ids::TypeId;
use axle_hir_core::naming;

use axle_hir::program::{HirProgram, HirTypeDef};

use crate::hover::render;

/// Build a [`SignatureHelp`] popup from the `method_index`-th contract of the
/// trait at `trait_id`.
///
/// Returns `None` when the ids are out of range or the type is not a trait.
/// `active` is clamped to the last parameter slot so an extra `,` the user
/// typed never produces an out-of-bounds active parameter.
///
/// # Errors
///
/// Returns `None` — not an error — when `trait_id` or `method_index` do not
/// resolve. The caller falls through to its next handler.
pub(super) fn trait_method_signature_help(
    hir: &HirProgram,
    trait_id: TypeId,
    method_index: u32,
    active: u32,
) -> Option<SignatureHelp> {
    let (_, def) = hir.types.get(trait_id.0 as usize)?;
    let methods = match def {
        HirTypeDef::Trait { methods, .. } => methods,
        _ => return None,
    };
    let m = methods.get(method_index as usize)?;
    // Skip the implicit `self` receiver — expose only the parameters the
    // caller types.
    let user_params: Vec<_> = m
        .params
        .iter()
        .filter(|p| p.name != naming::SELF_PARAM_NAME)
        .collect();
    let labels: Vec<String> = user_params
        .iter()
        .map(|p| format!("{}: {}", p.name, render::render_type(hir, &p.ty)))
        .collect();
    let max_param = labels.len().saturating_sub(1) as u32;
    let active_clamped = active.min(max_param);
    // Build the display label: `fn name(param: T, …) : R ! E`.
    let throws_suffix = if m.throws.is_empty() {
        String::new()
    } else {
        let set = m
            .throws
            .iter()
            .map(|t| render::render_type(hir, t))
            .collect::<Vec<_>>()
            .join(", ");
        format!(" ! {set}")
    };
    let sig_label = format!(
        "fn {}({}) : {}{}",
        m.name,
        labels.join(", "),
        render::render_type(hir, &m.return_type),
        throws_suffix,
    );
    let parameters: Vec<ParameterInformation> = labels
        .iter()
        .map(|l| ParameterInformation {
            label: ParameterLabel::Simple(l.clone()),
            documentation: None,
        })
        .collect();
    Some(SignatureHelp {
        signatures: vec![SignatureInformation {
            label: sig_label,
            documentation: None,
            parameters: Some(parameters),
            active_parameter: Some(active_clamped),
        }],
        active_signature: Some(0),
        active_parameter: Some(active_clamped),
    })
}
