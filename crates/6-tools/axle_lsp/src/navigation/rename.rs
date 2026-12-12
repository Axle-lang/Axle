//! `textDocument/rename` + `textDocument/prepareRename` handlers.
//!
//! `prepareRename` tells the editor whether the symbol under the
//! cursor is renameable and returns the range of the current
//! identifier. `rename` validates the new name, collects every
//! reference (declaration included), and emits a `WorkspaceEdit`
//! with one `TextEdit` per span.
//!
//! The cursor must sit on an identifier token ([`super::identifier_at`]): a
//! comment or a string literal never selects a symbol. The resolved symbol must
//! be spelled exactly as that identifier, and every edit is verified against the
//! text by [`super::rename_plan::EditPlan`], which refuses the whole rename on
//! the first range that does not spell the old name.
//!
//! A method that overrides, or is overridden by, a method of the same name is
//! refused ([`RenameRefusal::OverrideFamily`]), and a shorthand struct
//! initialiser `Name { x }` is split into `label: value` so the half that was
//! not selected keeps its name.
//!
//! Locals, parameters, user-declared functions, methods, fields, and types
//! (class / struct / trait / enum) are renameable; renames span every
//! file in the compilation unit. A type rename rewrites the declaration head,
//! every `new T()` / `T { … }` / `x as T` / `x is T` / `T::Variant`, and
//! every `: T` annotation. The synthetic constructor key (`T::__ctor`) is
//! derived from the type name by sema, so it stays consistent on the next
//! analysis with no edit of its own. Stdlib symbols and imports are refused —
//! they live outside the user's source, which this pass can't rewrite safely.

use tower_lsp::jsonrpc::{Error, ErrorCode};
use tower_lsp::lsp_types::{Position, PrepareRenameResponse, Url, WorkspaceEdit};

use axle_diagnostics::SourceId;
use axle_hir_core::naming;

use axle_hir::program::HirProgram;

use super::identifier_at::IdentifierAt;
use super::references::{classify_cursor, RefTarget};
use super::rename_plan::{EditPlan, RenameRefusal, ShorthandInits, ShorthandRole};
use super::type_refs;
use super::unit_view::UnitView;
use crate::session::analysis::Analysis;
use crate::session::conversions::{position_to_offset, to_tower_range};
use crate::session::document::Document;

/// `textDocument/prepareRename` — return the current identifier's
/// range iff it's renameable.
pub fn prepare(doc: &Document, position: Position) -> Option<PrepareRenameResponse> {
    let (report, analysis) = doc.current_analysis()?;
    let offset = position_to_offset(&doc.rope, position)?;
    let ident = IdentifierAt::locate(doc.doc_comments().0, report.source_id, offset).ok()?;
    // Only renameable symbols (locals, params, functions, methods, fields,
    // types) get a prepare response; refuse the rest by returning `None`.
    // A type identifier is recognised by name when it carries no HIR node of
    // its own (a `: T` annotation, a `class T` head, the `T` in `new T()`).
    analysis
        .renameable_target(report.source_id, offset, &ident.name)
        .ok()?;
    let range = to_tower_range(report.source_map.span_to_lsp_range(ident.span)?);
    Some(PrepareRenameResponse::RangeWithPlaceholder {
        range,
        placeholder: ident.name,
    })
}

impl Analysis {
    /// Resolve the symbol to rename at `offset` / `word`: the precise HIR node
    /// first — accepted only when the symbol it resolves to is spelled `word` —
    /// then, when the position bears no such node, a user type spelled `word`.
    /// Shared by [`prepare`] and [`rename`] so both agree on what's renameable.
    fn renameable_target(
        &self,
        source_id: SourceId,
        offset: u32,
        word: &str,
    ) -> Result<RefTarget, RenameRefusal> {
        let classified = self
            .span_index
            .smallest_enclosing(source_id, offset)
            .and_then(|node| classify_cursor(&self.hir, node));
        let named = classified.and_then(|target| {
            let spelling = target.name_in(&self.hir)?;
            (spelling == word).then_some(target)
        });
        if let Some(target) = named {
            return Ok(target);
        }
        if let Some(id) = type_refs::type_by_name(&self.hir, word) {
            return Ok(RefTarget::Type(id));
        }
        match classified.and_then(|target| target.name_in(&self.hir)) {
            Some(symbol) => Err(RenameRefusal::NotTheSymbolName {
                cursor: word.to_string(),
                symbol,
            }),
            None => Err(RenameRefusal::NotRenameable),
        }
    }
}

/// `textDocument/rename`. Returns either the workspace edit or a
/// structured LSP error explaining why the rename was refused.
pub fn rename(
    doc: &Document,
    uri: &Url,
    position: Position,
    new_name: &str,
) -> Result<Option<WorkspaceEdit>, Error> {
    if !axle_lexer::is_identifier(new_name) {
        return Err(invalid_params(format!(
            "`{}` is not a valid Axle identifier",
            new_name
        )));
    }
    if axle_lexer::KEYWORDS.contains(&new_name) {
        return Err(invalid_params(format!(
            "`{}` is a reserved keyword and can't be used as a name",
            new_name
        )));
    }

    let Some((report, analysis)) = doc.current_analysis() else {
        return Ok(None);
    };
    let Some(offset) = position_to_offset(&doc.rope, position) else {
        return Ok(None);
    };
    let Some(unit) = UnitView::of_report(report) else {
        return Ok(None);
    };
    let ident = IdentifierAt::locate(doc.doc_comments().0, report.source_id, offset)
        .map_err(|cursor| RenameRefusal::Cursor(cursor).into_error())?;
    let target = analysis
        .renameable_target(report.source_id, offset, &ident.name)
        .map_err(RenameRefusal::into_error)?;

    target.refuse_if_not_rewritable(unit.hir)?;
    if target.collides_with(unit.hir, new_name) {
        return Err(RenameRefusal::NameCollision {
            new_name: new_name.to_string(),
        }
        .into_error());
    }
    if target.is_override_family_member(unit.hir) {
        return Err(RenameRefusal::OverrideFamily { name: ident.name }.into_error());
    }
    // A declaration left behind would leave every renamed use dangling, so a
    // symbol whose declaration identifier cannot be located is not renamed.
    if target.declaration_name_span(&unit).is_none() {
        return Err(RenameRefusal::DeclarationNotLocated { name: ident.name }.into_error());
    }

    // A renamed function may be called from sibling modules in the same
    // project unit, so the plan resolves each edit's URI from its span's source
    // (falling back to the active doc).
    let spans = target.reference_spans(&unit, true);
    // A field renamed through `Name { x }` keeps its binding (`new: x`); a
    // binding renamed through it keeps its field (`x: new`).
    let shorthand = ShorthandInits {
        spans: unit.shorthand_init_spans(),
        role: match target {
            RefTarget::Field { .. } => ShorthandRole::Label,
            RefTarget::Local { .. }
            | RefTarget::Param { .. }
            | RefTarget::Function(_)
            | RefTarget::Method { .. }
            | RefTarget::Type(_) => ShorthandRole::Value,
        },
    };
    let plan = EditPlan::build(
        &spans,
        &ident.name,
        new_name,
        &shorthand,
        &report.source_map,
        uri,
    )
    .map_err(RenameRefusal::into_error)?;
    Ok(Some(plan.into_workspace_edit()))
}

impl RenameRefusal {
    /// The refusal as the structured `InvalidParams` error the client shows.
    fn into_error(self) -> Error {
        invalid_params(self.message())
    }
}

impl RefTarget {
    /// Refuse renames on symbols that live outside the user's source —
    /// synthetic ctor/dtor functions, stdlib-mangled names, and
    /// anonymous-source declarations. Locals / parameters are always in the
    /// user's source, so they pass through; a function or method is checked
    /// against its resolved declaration.
    fn refuse_if_not_rewritable(&self, hir: &HirProgram) -> Result<(), Error> {
        let f = match *self {
            RefTarget::Local { .. } | RefTarget::Param { .. } => return Ok(()),
            RefTarget::Function(fid) => hir.functions.get(fid.0 as usize),
            RefTarget::Method { class, method } => hir.resolve_method(class, method),
            RefTarget::Field { origin, .. } => {
                // A field lives in its owning type's declaration; refuse when
                // that type is stdlib / generated (no source span to rewrite).
                return match hir.type_def_span(origin) {
                    Some(s) if !s.source().is_anonymous() => Ok(()),
                    _ => Err(invalid_params(
                        "Cannot rename a field of a stdlib, generated or instantiated type.",
                    )),
                };
            }
            RefTarget::Type(id) => {
                // A type is rewritable only when its declaration lives in user
                // source — a stdlib / generated type has no head to rename.
                return match hir.type_def_span(id) {
                    Some(s) if !s.source().is_anonymous() => Ok(()),
                    _ => Err(invalid_params(
                        "Cannot rename a stdlib, generated or instantiated type.",
                    )),
                };
            }
        };
        let Some(f) = f else {
            return Err(invalid_params("Symbol declaration not found"));
        };
        if naming::is_synthetic_function(&f.name) {
            return Err(invalid_params(
                "Cannot rename compiler-synthesised functions (constructors / destructors).",
            ));
        }
        if f.span.source().is_anonymous() {
            return Err(invalid_params(
                "Cannot rename a symbol that has no source location (stdlib or generated).",
            ));
        }
        Ok(())
    }
}

fn invalid_params(message: impl Into<String>) -> Error {
    Error {
        code: ErrorCode::InvalidParams,
        message: message.into().into(),
        data: None,
    }
}
