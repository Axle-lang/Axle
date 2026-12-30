//! Signature help for a call through a trait. No function body answers such a
//! call, so the popup is read off the contract.

use tower_lsp::lsp_types::{
    ParameterInformation, ParameterLabel, SignatureHelp, SignatureInformation,
};

use axle_hir_core::ids::TypeId;
use axle_hir_core::positions::TraitMethodIndex;

use axle_hir::program::HirProgram;

use crate::hover::render;

/// The popup of the `method_index`-th method of `trait_id`, `None` when the ids
/// name none. An extra `,` keeps the last parameter highlighted.
pub(super) fn trait_method_signature_help(
    hir: &HirProgram,
    trait_id: TypeId,
    method_index: TraitMethodIndex,
    active: u32,
) -> Option<SignatureHelp> {
    let method = hir.trait_method_at(trait_id, method_index)?;
    let last_parameter = method.params.len().saturating_sub(1) as u32;
    let active = Some(active.min(last_parameter));
    let parameters = render::contract_labels(hir, method)
        .into_iter()
        .map(|label| ParameterInformation {
            label: ParameterLabel::Simple(label),
            documentation: None,
        })
        .collect();
    Some(SignatureHelp {
        signatures: vec![SignatureInformation {
            label: render::contract_signature(hir, method),
            documentation: None,
            parameters: Some(parameters),
            active_parameter: active,
        }],
        active_signature: Some(0),
        active_parameter: active,
    })
}
