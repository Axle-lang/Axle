//! `textDocument/codeAction` handler.
//!
//! Surfaces quick fixes for a small set of diagnostic codes:
//!
//! - **E0002** — *Undefined variable*. Suggest the closest
//!   user-declared local / param / top-level function by Levenshtein
//!   distance (≤ 3).
//!
//! The action rewrites the offending identifier in place via a
//! single-file `WorkspaceEdit`. More codes can be added one at a
//! time without touching the dispatcher — `candidates_for`
//! centralises the per-code logic.

use crate::document::Document;
use axle_hir::HirProgram;
use axle_sema::ErrorCode;
use std::collections::HashMap;
use tower_lsp::lsp_types::{
    CodeAction, CodeActionKind, CodeActionOrCommand, CodeActionParams, NumberOrString, Range,
    TextEdit, Url, WorkspaceEdit,
};

const MAX_LEVENSHTEIN_DISTANCE: usize = 3;
const MAX_SUGGESTIONS: usize = 3;

pub fn actions(doc: &Document, params: &CodeActionParams) -> Vec<CodeActionOrCommand> {
    // Prefer the current analysis when available, fall back to the
    // last-good HIR so code actions still fire during error states.
    // The stale HIR's byte offsets are unusable, but symbol *names*
    // are what we need for Levenshtein-driven suggestions.
    let hir = match doc
        .report
        .as_ref()
        .and_then(|r| r.analysis.as_ref())
        .or(doc.last_good_analysis.as_ref())
    {
        Some(a) => &a.hir,
        None => return Vec::new(),
    };

    let mut out = Vec::new();
    for diag in &params.context.diagnostics {
        let Some(code_str) = diag_code(diag) else {
            continue;
        };
        for action in candidates_for(
            &code_str,
            &diag.message,
            diag.range,
            &params.text_document.uri,
            hir,
        ) {
            out.push(CodeActionOrCommand::CodeAction(action));
        }
    }
    out
}

fn diag_code(d: &tower_lsp::lsp_types::Diagnostic) -> Option<String> {
    match &d.code {
        Some(NumberOrString::String(s)) => Some(s.clone()),
        Some(NumberOrString::Number(n)) => Some(n.to_string()),
        None => None,
    }
}

fn candidates_for(
    code: &str,
    message: &str,
    range: Range,
    uri: &Url,
    hir: &HirProgram,
) -> Vec<CodeAction> {
    if code != format!("{:?}", ErrorCode::E0002) {
        return Vec::new();
    }
    let Some(undefined) = parse_undefined_name(message) else {
        return Vec::new();
    };
    suggest_replacements(&undefined, range, uri, hir)
}

fn parse_undefined_name(message: &str) -> Option<String> {
    // `SemanticError::undefined_variable` formats as "Undefined variable: NAME".
    message
        .split_once("Undefined variable:")
        .map(|(_, n)| {
            n.trim()
                .trim_end_matches('\'')
                .trim_start_matches('\'')
                .to_string()
        })
        .filter(|s| !s.is_empty())
}

fn suggest_replacements(
    undefined: &str,
    range: Range,
    uri: &Url,
    hir: &HirProgram,
) -> Vec<CodeAction> {
    let mut candidates: Vec<(usize, String)> = Vec::new();
    for f in &hir.functions {
        if f.name.contains("::__") {
            continue;
        }
        let d = levenshtein(undefined, &f.name);
        if d <= MAX_LEVENSHTEIN_DISTANCE {
            candidates.push((d, f.name.clone()));
        }
        for p in &f.params {
            let d = levenshtein(undefined, &p.name);
            if d <= MAX_LEVENSHTEIN_DISTANCE {
                candidates.push((d, p.name.clone()));
            }
        }
        for l in &f.locals {
            let d = levenshtein(undefined, &l.name);
            if d <= MAX_LEVENSHTEIN_DISTANCE {
                candidates.push((d, l.name.clone()));
            }
        }
    }
    candidates.sort_by_key(|(d, _)| *d);
    candidates.dedup_by(|a, b| a.1 == b.1);
    candidates.truncate(MAX_SUGGESTIONS);

    candidates
        .into_iter()
        .map(|(_, name)| replace_action(uri, range, undefined, &name))
        .collect()
}

fn replace_action(uri: &Url, range: Range, undefined: &str, replacement: &str) -> CodeAction {
    let mut changes = HashMap::new();
    changes.insert(
        uri.clone(),
        vec![TextEdit {
            range,
            new_text: replacement.to_string(),
        }],
    );
    CodeAction {
        title: format!("Replace `{}` with `{}`", undefined, replacement),
        kind: Some(CodeActionKind::QUICKFIX),
        diagnostics: None,
        edit: Some(WorkspaceEdit {
            changes: Some(changes),
            document_changes: None,
            change_annotations: None,
        }),
        command: None,
        is_preferred: Some(false),
        disabled: None,
        data: None,
    }
}

/// Plain Levenshtein distance on byte-level characters. Sufficient
/// for identifier fuzzy-matching where everything's ASCII.
fn levenshtein(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let n = a.len();
    let m = b.len();
    if n == 0 {
        return m;
    }
    if m == 0 {
        return n;
    }
    let mut prev: Vec<usize> = (0..=m).collect();
    let mut curr: Vec<usize> = vec![0; m + 1];
    for i in 1..=n {
        curr[0] = i;
        for j in 1..=m {
            let cost = if a[i - 1] == b[j - 1] { 0 } else { 1 };
            curr[j] = (prev[j] + 1).min(curr[j - 1] + 1).min(prev[j - 1] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[m]
}
