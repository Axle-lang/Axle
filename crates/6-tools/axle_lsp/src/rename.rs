//! `textDocument/rename` + `textDocument/prepareRename` handlers.
//!
//! `prepareRename` tells the editor whether the symbol under the
//! cursor is renameable and returns the range of the current
//! identifier. `rename` validates the new name, collects every
//! reference (declaration included), and emits a `WorkspaceEdit`
//! with one `TextEdit` per span.
//!
//! Locals, parameters, user-declared functions, methods, fields, and types
//! (class / struct / trait / enum) are renameable; renames span every
//! file in the compilation unit. A type rename rewrites the declaration head,
//! every `new T()` / `T { … }` / `x as T` / `x is T` / `T::Variant`, and
//! every `: T` annotation. The synthetic constructor key (`T::__ctor`) is
//! derived from the type name by sema, so it stays consistent on the next
//! analysis with no edit of its own. Stdlib symbols and imports are refused —
//! they live outside the user's source, which this pass can't rewrite safely.

use std::collections::HashMap;

use tower_lsp::jsonrpc::{Error, ErrorCode};
use tower_lsp::lsp_types::{Position, PrepareRenameResponse, TextEdit, Url, WorkspaceEdit};

use axle_diagnostics::Span;
use axle_hir::{naming, HirProgram};

use crate::analysis::Analysis;
use crate::conversions::{position_to_offset, to_tower_range};
use crate::document::Document;
use crate::references::{classify_cursor, collect_reference_spans, RefTarget};
use crate::{conversions, type_refs};

/// `textDocument/prepareRename` — return the current identifier's
/// range iff it's renameable.
pub fn prepare(doc: &Document, position: Position) -> Option<PrepareRenameResponse> {
    let report = doc.report.as_ref()?;
    let analysis = report.analysis.as_ref()?;
    let offset = position_to_offset(&doc.rope, position)?;
    let (start, end, placeholder) = word_at_offset(&doc.rope, offset)?;
    // Only renameable symbols (locals, params, functions, methods, fields,
    // types) get a prepare response; refuse the rest by returning `None`.
    // A type identifier is recognised by name when it carries no HIR node of
    // its own (a `: T` annotation, a `class T` head, the `T` in `new T()`).
    resolve_target(analysis, report.source_id, offset, &placeholder)?;
    let span = Span::with_source(report.source_id, start, end);
    let range = to_tower_range(report.source_map.span_to_lsp_range(span)?);
    Some(PrepareRenameResponse::RangeWithPlaceholder { range, placeholder })
}

/// Resolve the symbol to rename at `offset` / `word`: the precise HIR node
/// first, then — when the position bears no node — a user type spelled
/// `word`. Shared by [`prepare`] and [`rename`] so both agree on what's
/// renameable.
fn resolve_target(
    analysis: &Analysis,
    source_id: axle_diagnostics::SourceId,
    offset: u32,
    word: &str,
) -> Option<RefTarget> {
    analysis
        .span_index
        .smallest_enclosing(source_id, offset)
        .and_then(|node| classify_cursor(&analysis.hir, node))
        .or_else(|| type_refs::type_by_name(&analysis.hir, word).map(RefTarget::Type))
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

    let Some(report) = doc.report.as_ref() else {
        return Ok(None);
    };
    let Some(analysis) = report.analysis.as_ref() else {
        return Ok(None);
    };
    let Some(offset) = position_to_offset(&doc.rope, position) else {
        return Ok(None);
    };
    let Some((_, _, word)) = word_at_offset(&doc.rope, offset) else {
        return Ok(None);
    };
    let Some(target) = resolve_target(analysis, report.source_id, offset, &word) else {
        return Err(invalid_params(
            "This symbol can't be renamed — only locals, parameters, functions, methods, fields, and types are supported.",
        ));
    };

    refuse_if_synthetic(&analysis.hir, target)?;

    // Group edits by their file: a renamed function may be called from
    // sibling modules in the same project unit, so every occurrence's URI
    // is resolved from its span's source (falling back to the active doc).
    let spans = collect_reference_spans(&analysis.hir, &report.source_map, target, true);
    let mut changes: HashMap<Url, Vec<TextEdit>> = HashMap::new();
    for span in spans {
        let Some(range) = report
            .source_map
            .span_to_lsp_range(span)
            .map(to_tower_range)
        else {
            continue;
        };
        let edit_uri = conversions::uri_for_source(&report.source_map, span.source())
            .unwrap_or_else(|| uri.clone());
        changes.entry(edit_uri).or_default().push(TextEdit {
            range,
            new_text: new_name.to_string(),
        });
    }
    if changes.values().all(Vec::is_empty) {
        return Ok(None);
    }

    Ok(Some(WorkspaceEdit {
        changes: Some(changes),
        document_changes: None,
        change_annotations: None,
    }))
}

/// The identifier word covering `offset` in the rope: its byte range and
/// text. Scans left then right over identifier bytes (`[A-Za-z0-9_]`);
/// returns `None` when the cursor is not on an identifier or the word
/// doesn't start with an identifier-start character.
fn word_at_offset(rope: &ropey::Rope, offset: u32) -> Option<(u32, u32, String)> {
    let len = rope.len_bytes() as u32;
    if offset > len {
        return None;
    }
    let is_word = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let mut start = offset;
    while start > 0 && is_word(rope.byte((start - 1) as usize)) {
        start -= 1;
    }
    let mut end = offset;
    while end < len && is_word(rope.byte(end as usize)) {
        end += 1;
    }
    if start == end {
        return None;
    }
    let text = rope.byte_slice(start as usize..end as usize).to_string();
    let first = text.chars().next()?;
    if !(first.is_ascii_alphabetic() || first == '_') {
        return None;
    }
    Some((start, end, text))
}

/// Refuse renames on symbols that live outside the user's source —
/// synthetic ctor/dtor functions, stdlib-mangled names, and
/// anonymous-source declarations. Locals / parameters are always in the
/// user's source, so they pass through; a function or method is checked
/// against its resolved declaration.
fn refuse_if_synthetic(hir: &HirProgram, target: RefTarget) -> Result<(), Error> {
    let f = match target {
        RefTarget::Local { .. } | RefTarget::Param { .. } => return Ok(()),
        RefTarget::Function(fid) => hir.functions.get(fid.0 as usize),
        RefTarget::Method { class, method } => hir.resolve_method(class, method),
        RefTarget::Field { origin, .. } => {
            // A field lives in its owning type's declaration; refuse when
            // that type is stdlib / generated (no source span to rewrite).
            return match hir.type_def_span(origin) {
                Some(s) if !s.source().is_anonymous() => Ok(()),
                _ => Err(invalid_params(
                    "Cannot rename a field of a stdlib or generated type.",
                )),
            };
        }
        RefTarget::Type(id) => {
            // A type is rewritable only when its declaration lives in user
            // source — a stdlib / generated type has no head to rename.
            return match hir.type_def_span(id) {
                Some(s) if !s.source().is_anonymous() => Ok(()),
                _ => Err(invalid_params("Cannot rename a stdlib or generated type.")),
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

fn invalid_params(message: impl Into<String>) -> Error {
    Error {
        code: ErrorCode::InvalidParams,
        message: message.into().into(),
        data: None,
    }
}
