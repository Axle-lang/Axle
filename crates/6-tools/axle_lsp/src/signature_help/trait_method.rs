//! Signature help for a call through a trait. No function body answers such a
//! call, so the popup is read off the contract.

use tower_lsp::lsp_types::{
    Documentation, MarkupContent, MarkupKind, ParameterInformation, ParameterLabel, SignatureHelp,
    SignatureInformation,
};

use axle_hir::program::{HirProgram, HirTraitMethod};

use crate::hover::render;

/// The popup of `contract`, whose doc is `doc`. An extra `,` keeps the last
/// parameter highlighted.
pub(super) fn trait_method_signature_help(
    hir: &HirProgram,
    contract: &HirTraitMethod,
    active: u32,
    doc: Option<String>,
) -> SignatureHelp {
    let last_parameter = contract.params.len().saturating_sub(1) as u32;
    let active = Some(active.min(last_parameter));
    let parameters = render::contract_labels(hir, contract)
        .into_iter()
        .map(|label| ParameterInformation {
            label: ParameterLabel::Simple(label),
            documentation: None,
        })
        .collect();
    let documentation = doc.map(|value| {
        Documentation::MarkupContent(MarkupContent {
            kind: MarkupKind::Markdown,
            value,
        })
    });
    SignatureHelp {
        signatures: vec![SignatureInformation {
            label: render::contract_signature(hir, contract),
            documentation,
            parameters: Some(parameters),
            active_parameter: active,
        }],
        active_signature: Some(0),
        active_parameter: active,
    }
}
