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

/// Render a function's signature (`fn name(p: T, …) : R`) for a hover,
/// outline detail, or completion detail — one spelling, shared.
pub fn function_signature(hir: &HirProgram, f: &HirFunction) -> String {
    let params: Vec<String> = f
        .params
        .iter()
        .map(|p| format!("{}: {}", p.name, render_type(hir, &p.ty)))
        .collect();
    format!(
        "fn {}({}) : {}",
        f.name,
        params.join(", "),
        render_type(hir, &f.return_type)
    )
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
