//! One crate as [`Lowering`](super::Lowering) takes it, and the name a
//! type-introducing declaration declares. Neither holds lowering state.

use axle_hir_core::ids::CrateId;

use axle_ast::declaration::DeclarationKind;
use axle_ast::program::Program;

/// One crate's front-half input: its id, dependency aliases, and parsed
/// AST. A single-crate build wraps its one `Program` as a `CrateFront`
/// with [`CrateId::ROOT`] and no dependencies, so both paths share the
/// same loop body.
pub struct CrateFront<'a> {
    /// Topological crate id (dependencies carry smaller ids).
    pub id: CrateId,
    /// `(alias, target)` for each direct dependency.
    pub deps: Vec<(String, CrateId)>,
    /// The crate's AST, already filtered for the target.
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
