//! `textDocument/rename` + `textDocument/prepareRename` handlers.
//!
//! `prepareRename` tells the editor whether the symbol under the
//! cursor is renameable and returns the range of the current
//! identifier. `rename` validates the new name, collects every
//! reference (declaration included), and emits a `WorkspaceEdit`
//! with one `TextEdit` per span.
//!
//! Only locals, parameters, and user-declared top-level functions
//! are renameable. Methods, fields, stdlib symbols, and imports are
//! refused — they cross module boundaries or live outside the user's
//! source, which this pass can't rewrite safely.

use crate::conversions::{position_to_offset, to_tower_range};
use crate::document::Document;
use crate::references::{classify_cursor, collect_reference_spans, RefTarget};
use axle_hir::HirProgram;
use std::collections::HashMap;
use tower_lsp::jsonrpc::{Error, ErrorCode};
use tower_lsp::lsp_types::{Position, PrepareRenameResponse, TextEdit, Url, WorkspaceEdit};

/// `textDocument/prepareRename` — return the current identifier's
/// range iff it's renameable.
pub fn prepare(doc: &Document, position: Position) -> Option<PrepareRenameResponse> {
    let report = doc.report.as_ref()?;
    let analysis = report.analysis.as_ref()?;
    let offset = position_to_offset(&doc.rope, position)?;
    let node = analysis
        .span_index
        .smallest_enclosing(report.source_id, offset)?;
    // Only renameable symbols (locals, params, user functions) get a
    // prepare response; refuse the rest by returning `None`.
    classify_cursor(&analysis.hir, node)?;
    let (start, end, placeholder) = word_at_offset(&doc.rope, offset)?;
    let span = axle_diagnostics::Span::with_source(report.source_id, start, end);
    let range = to_tower_range(report.source_map.span_to_lsp_range(span)?);
    Some(PrepareRenameResponse::RangeWithPlaceholder { range, placeholder })
}

/// `textDocument/rename`. Returns either the workspace edit or a
/// structured LSP error explaining why the rename was refused.
pub fn rename(
    doc: &Document,
    uri: &Url,
    position: Position,
    new_name: &str,
) -> Result<Option<WorkspaceEdit>, Error> {
    if !is_valid_identifier(new_name) {
        return Err(invalid_params(format!(
            "`{}` is not a valid Axle identifier",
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
    let Some(node) = analysis
        .span_index
        .smallest_enclosing(report.source_id, offset)
    else {
        return Ok(None);
    };
    let Some(target) = classify_cursor(&analysis.hir, node) else {
        return Err(invalid_params(
            "This symbol can't be renamed — only locals, parameters, and user-defined functions are supported.",
        ));
    };

    refuse_if_synthetic(&analysis.hir, target)?;

    // Group edits by their file: a renamed function may be called from
    // sibling modules in the same project unit, so every occurrence's URI
    // is resolved from its span's source (falling back to the active doc).
    let spans = collect_reference_spans(&analysis.hir, target, true);
    let mut changes: HashMap<Url, Vec<TextEdit>> = HashMap::new();
    for span in spans {
        let Some(range) = report
            .source_map
            .span_to_lsp_range(span)
            .map(to_tower_range)
        else {
            continue;
        };
        let edit_uri = crate::conversions::uri_for_source(&report.source_map, span.source())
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

fn is_valid_identifier(s: &str) -> bool {
    let mut chars = s.chars();
    let first = match chars.next() {
        Some(c) => c,
        None => return false,
    };
    if !(first.is_ascii_alphabetic() || first == '_') {
        return false;
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Refuse renames on symbols that live outside the user's source —
/// synthetic ctor/dtor functions, stdlib-mangled names, and
/// anonymous-source declarations.
fn refuse_if_synthetic(hir: &HirProgram, target: RefTarget) -> Result<(), Error> {
    if let RefTarget::Function(fid) = target {
        let Some(f) = hir.functions.get(fid.0 as usize) else {
            return Err(invalid_params("Function id out of range"));
        };
        if axle_hir::naming::is_synthetic_function(&f.name) {
            return Err(invalid_params(
                "Cannot rename compiler-synthesised functions (constructors / destructors).",
            ));
        }
        if f.span.source().is_anonymous() {
            return Err(invalid_params(
                "Cannot rename a function that has no source location.",
            ));
        }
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
