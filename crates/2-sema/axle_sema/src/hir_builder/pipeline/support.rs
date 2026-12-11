//! Plain data + pure helpers for the [`super::orchestrate::SemaPipeline`]
//! driver: the per-crate front-half input, the exported-type name
//! extractor, and the deterministic diagnostic sort. None hold pipeline
//! state — they are split out so the orchestrator file stays focused on
//! phase ordering.

use axle_ast::{DeclarationKind, Program};
use axle_hir::CrateId;

use crate::SemanticError;

/// One crate's front-half input: its id, dependency aliases, and parsed
/// AST. A single-crate build wraps its one `Program` as a `CrateFront`
/// with [`CrateId::ROOT`] and no dependencies, so both paths share the
/// same loop body.
pub(crate) struct CrateFront<'a> {
    pub id: CrateId,
    pub deps: Vec<(String, CrateId)>,
    pub ast: &'a Program,
}

/// The declared name of a type-introducing declaration (struct / class /
/// exception / trait / enum / alias), or `None` for any other kind. It keys a
/// crate's exported types and the names a crate declares.
///
/// Exhaustive on purpose: a wildcard here answers `None` for a type-declaring
/// kind added later, and the only symptom is a type a dependent crate cannot
/// name — no diagnostic, and nothing that fails to compile.
pub(crate) fn type_decl_name(kind: &DeclarationKind) -> Option<&str> {
    match kind {
        DeclarationKind::Struct(s) => Some(&s.name),
        DeclarationKind::Class(c) => Some(&c.name),
        DeclarationKind::Exception(e) => Some(&e.name),
        DeclarationKind::Trait(t) => Some(&t.name),
        DeclarationKind::Enum(e) => Some(&e.name),
        DeclarationKind::TypeAlias(t) => Some(&t.name),
        DeclarationKind::Function(_)
        | DeclarationKind::Variable(_)
        | DeclarationKind::Impl(_)
        | DeclarationKind::Use(_) => None,
    }
}

/// Stable sort by `(span.start, code)` so the diagnostic order is
/// deterministic across pass reshuffles — LSP / CLI consumers and
/// tests can rely on it matching source order.
pub(crate) fn sort_errors(errors: &mut [SemanticError]) {
    errors.sort_by_key(|e| (e.span.start(), e.code as u32));
}
