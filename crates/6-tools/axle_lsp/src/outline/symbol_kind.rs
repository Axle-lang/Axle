//! The icon the editor shows beside a type, for every list of symbols.

use tower_lsp::lsp_types::SymbolKind;

use axle_hir::program::HirTypeDef;

/// The kind `def` is listed under. `None` for an alias: it is a second name for a
/// type that already has its own entry.
pub(crate) fn of_type(def: &HirTypeDef) -> Option<SymbolKind> {
    match def {
        HirTypeDef::Class { .. } | HirTypeDef::Exception { .. } => Some(SymbolKind::CLASS),
        HirTypeDef::Struct { .. } => Some(SymbolKind::STRUCT),
        HirTypeDef::Trait { .. } => Some(SymbolKind::INTERFACE),
        HirTypeDef::Enum { .. } => Some(SymbolKind::ENUM),
        HirTypeDef::Alias { .. } => None,
    }
}
