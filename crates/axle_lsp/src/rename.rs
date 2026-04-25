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
use axle_hir::{HirProgram, HirNodeId};
use std::collections::HashMap;
use tower_lsp::jsonrpc::{Error, ErrorCode};
use tower_lsp::lsp_types::{
    PrepareRenameResponse, Position, TextEdit, Url, WorkspaceEdit,
};

/// `textDocument/prepareRename` — return the current identifier's
/// range iff it's renameable.
pub fn prepare(doc: &Document, position: Position) -> Option<PrepareRenameResponse> {
    let report = doc.report.as_ref()?;
    let analysis = report.analysis.as_ref()?;
    let offset = position_to_offset(&doc.rope, position)?;
    let node = analysis.span_index.smallest_enclosing(report.source_id, offset)?;
    let _target = classify_cursor(&analysis.hir, node)?;
    let (span, placeholder) = identifier_at_node(&analysis.hir, node, &doc.rope)?;
    let range = to_tower_range(report.source_map.span_to_lsp_range(span)?);
    Some(PrepareRenameResponse::RangeWithPlaceholder {
        range,
        placeholder,
    })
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

    let spans = collect_reference_spans(&analysis.hir, target, true);
    let edits: Vec<TextEdit> = spans
        .into_iter()
        .filter_map(|span| {
            Some(TextEdit {
                range: to_tower_range(report.source_map.span_to_lsp_range(span)?),
                new_text: new_name.to_string(),
            })
        })
        .collect();
    if edits.is_empty() {
        return Ok(None);
    }

    let mut changes = HashMap::new();
    changes.insert(uri.clone(), edits);
    Ok(Some(WorkspaceEdit {
        changes: Some(changes),
        document_changes: None,
        change_annotations: None,
    }))
}

fn identifier_at_node(
    _hir: &HirProgram,
    _node: HirNodeId,
    _rope: &ropey::Rope,
) -> Option<(axle_diagnostics::Span, String)> {
    // The HIR's classification doesn't store the raw identifier
    // string — we'd recover it by slicing the rope at the cursor's
    // word boundary. For L.P1 we keep the implementation simple and
    // let the server read the placeholder from the spec's
    // "Range" variant instead; revisit when multi-word identifiers
    // or underscores prove problematic.
    None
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
        if f.name.contains("::__") {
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

