//! Type rendering for the LSP — the single source of truth.
//!
//! Every user-facing type spelling (hover, signature help, inlay hints,
//! the document outline, completion details) routes through here so the
//! LSP shows the exact same surface as compiler diagnostics. The
//! rendering itself is [`axle_sema::pretty`] — the SSOT sema already uses
//! for its own error messages; this module is the LSP's thin entry point
//! onto it, so the two can never drift (`Point*`, `Array<T>`, `null` are
//! spelled once).

use axle_hir::{HirFunction, HirProgram, HirType, TypeId};

/// Render a resolved [`HirType`] to its Axle surface spelling.
pub fn render_type(hir: &HirProgram, ty: &HirType) -> String {
    axle_sema::pretty::pretty_type(&hir.types, ty)
}

/// One `name: Type` label per *user-facing* parameter — the synthetic
/// `self` receiver sema stamps at `params[0]` of methods/ctors is
/// skipped, so labels line up with the arguments the user types.
pub fn param_labels(hir: &HirProgram, f: &HirFunction) -> Vec<String> {
    let params = match f.params.split_first() {
        Some((first, rest)) if first.name == axle_hir::naming::SELF_PARAM_NAME => rest,
        _ => &f.params[..],
    };
    params
        .iter()
        .map(|p| format!("{}: {}", p.name, render_type(hir, &p.ty)))
        .collect()
}

/// Assemble the canonical signature spelling from pre-rendered labels.
pub fn signature_from_labels(hir: &HirProgram, f: &HirFunction, labels: &[String]) -> String {
    format!(
        "fn {}({}) : {}",
        f.name,
        labels.join(", "),
        render_type(hir, &f.return_type)
    )
}

/// Render a function's signature (`fn name(p: T, …) : R`) for a hover,
/// outline detail, or completion detail — one spelling, shared.
pub fn function_signature(hir: &HirProgram, f: &HirFunction) -> String {
    signature_from_labels(hir, f, &param_labels(hir, f))
}

/// Render a [`TypeId`] to its declared name (`TypeId(N)` if the id hasn't
/// been registered).
pub fn render_type_id(hir: &HirProgram, id: TypeId) -> String {
    axle_sema::pretty::pretty_type_id(&hir.types, id)
}

/// The declared name of a user type, or `None` when it isn't registered —
/// for callers that must distinguish a real type from a fallback.
pub fn type_name(hir: &HirProgram, id: TypeId) -> Option<String> {
    axle_sema::pretty::type_name(&hir.types, id).map(str::to_owned)
}
