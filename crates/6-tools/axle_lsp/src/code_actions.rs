//! `textDocument/codeAction` handler.
//!
//! Surfaces quick fixes for a small set of diagnostic codes:
//!
//! **E0002** — *Undefined name* ("Undefined variable / function",
//! "`X` is not in scope"). Two complementary fixes are offered:
//!
//! - *Add import* — when `X` names a stdlib class / trait /
//!   function / type, insert `use std::…::X;` after the last existing
//!   `use`. The path is the full module path the compiler's own
//!   diagnostic hint suggests, so the inserted import always resolves.
//! - *Replace* — the closest user-declared local / param / top-level
//!   function by Levenshtein distance (≤ 3), for typos.
//!
//! Each action emits a single-file `WorkspaceEdit`. More codes can be
//! added without touching the dispatcher — `candidates_for`
//! centralises the per-code logic.

mod unused;

use std::collections::HashMap;
use std::mem;

use tower_lsp::lsp_types::{
    CodeAction, CodeActionKind, CodeActionOrCommand, CodeActionParams, NumberOrString, Position,
    Range, TextEdit, Url, WorkspaceEdit,
};

use axle_hir::{naming, HirProgram};

use axle_lexer::token::kw;
use axle_sema::{ErrorCode, SemanticErrorData};

use crate::document::Document;
use crate::imports::{self, module_use_path};
use crate::stdlib::stdlib;
use crate::{code_actions_gen, conversions, lints};

const MAX_LEVENSHTEIN_DISTANCE: usize = 3;
const MAX_SUGGESTIONS: usize = 3;

pub fn actions(doc: &Document, params: &CodeActionParams) -> Vec<CodeActionOrCommand> {
    // Typo replacements need a HIR (current, or the last-good one so
    // they still fire mid-error). Auto-import does not — it reads only
    // the stdlib metadata — so a missing HIR must not suppress it.
    let hir = doc
        .report
        .as_ref()
        .and_then(|r| r.analysis.as_ref())
        .or(doc.last_good_analysis.as_ref())
        .map(|a| &a.hir);
    let import_at = imports::insert_position(&doc.rope);

    let mut out = Vec::new();
    for diag in &params.context.diagnostics {
        let Some(code_str) = diag_code(diag) else {
            continue;
        };
        // `let` → `const` quick fix for the prefer-const lint.
        if code_str == lints::PREFER_CONST {
            if let Some(action) = prefer_const_action(doc, diag, &params.text_document.uri) {
                out.push(CodeActionOrCommand::CodeAction(action));
            }
            continue;
        }
        // `_`-prefix / remove fixes for the unused-binding lint.
        if code_str == lints::UNUSED {
            for action in unused::actions(doc, diag, &params.text_document.uri) {
                out.push(CodeActionOrCommand::CodeAction(action));
            }
            continue;
        }
        let undefined = resolve_undefined_name(diag);
        for action in candidates_for(
            &code_str,
            undefined.as_deref(),
            diag.range,
            &params.text_document.uri,
            hir,
            import_at,
        ) {
            out.push(CodeActionOrCommand::CodeAction(action));
        }
    }
    // Generative fixes (fill args, generate constructor, implement trait
    // methods) are cursor-driven, not diagnostic-driven, so they're collected
    // independently of the diagnostics loop above.
    out.extend(code_actions_gen::context_actions(doc, params));
    out
}

/// Quick fix for the prefer-const lint: rewrite the `let` keyword that
/// introduces the flagged binding to `const`. The lint's range is the
/// identifier; the `let` is found just before it on the same line. The
/// scan works on bytes, so the found offset is converted back to the
/// UTF-16 column the editor expects (text before the keyword may be
/// non-ASCII).
fn prefer_const_action(
    doc: &Document,
    diag: &tower_lsp::lsp_types::Diagnostic,
    uri: &Url,
) -> Option<CodeAction> {
    let line_idx = diag.range.start.line as usize;
    if line_idx >= doc.rope.len_lines() {
        return None;
    }
    let line_start = doc.rope.line_to_byte(line_idx);
    let diag_off = conversions::position_to_offset(&doc.rope, diag.range.start)? as usize;
    if diag_off < line_start {
        return None;
    }
    let head = doc.rope.byte_slice(line_start..diag_off).to_string();
    let kw_at = last_word(&head, kw::LET)?;
    let kw_col: u32 = head[..kw_at].chars().map(|c| c.len_utf16() as u32).sum();
    let range = Range {
        start: Position::new(diag.range.start.line, kw_col),
        end: Position::new(diag.range.start.line, kw_col + kw::LET.len() as u32),
    };
    let mut changes = HashMap::new();
    changes.insert(
        uri.clone(),
        vec![TextEdit {
            range,
            new_text: kw::CONST.to_string(),
        }],
    );
    Some(CodeAction {
        title: "Change `let` to `const`".to_string(),
        kind: Some(CodeActionKind::QUICKFIX),
        diagnostics: Some(vec![diag.clone()]),
        edit: Some(WorkspaceEdit {
            changes: Some(changes),
            document_changes: None,
            change_annotations: None,
        }),
        ..Default::default()
    })
}

/// Byte offset of the last standalone `word` in `head` (bounded by
/// non-identifier characters), or `None`.
fn last_word(head: &str, word: &str) -> Option<usize> {
    let bytes = head.as_bytes();
    let is_ident = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let mut found = None;
    let mut from = 0;
    while let Some(rel) = head[from..].find(word) {
        let at = from + rel;
        let before_ok = at == 0 || !is_ident(bytes[at - 1]);
        let after = at + word.len();
        let after_ok = after >= bytes.len() || !is_ident(bytes[after]);
        if before_ok && after_ok {
            found = Some(at);
        }
        from = at + 1;
    }
    found
}

fn diag_code(d: &tower_lsp::lsp_types::Diagnostic) -> Option<String> {
    match &d.code {
        Some(NumberOrString::String(s)) => Some(s.clone()),
        Some(NumberOrString::Number(n)) => Some(n.to_string()),
        None => None,
    }
}

/// Resolve the offending name of an E0002 diagnostic. Prefers the
/// structured [`SemanticErrorData`] the sema attaches (round-tripped via
/// `Diagnostic.data`), falling back to parsing the rendered message for
/// clients that drop `data` or for diagnostics minted before the field
/// existed.
fn resolve_undefined_name(diag: &tower_lsp::lsp_types::Diagnostic) -> Option<String> {
    let structured = diag
        .data
        .as_ref()
        .and_then(|v| serde_json::from_value::<SemanticErrorData>(v.clone()).ok());
    match structured {
        Some(SemanticErrorData::UndefinedName { name, .. })
        | Some(SemanticErrorData::StdlibTypeNeedsUse { name, .. }) => Some(name),
        _ => parse_undefined_name(&diag.message),
    }
}

fn candidates_for(
    code: &str,
    undefined: Option<&str>,
    range: Range,
    uri: &Url,
    hir: Option<&HirProgram>,
    import_at: Position,
) -> Vec<CodeAction> {
    // Compare via the stable wire spelling (`E0002`), the source of
    // truth for the code's text form across the LSP boundary.
    if code != ErrorCode::E0002.stable_id() {
        return Vec::new();
    }
    let Some(undefined) = undefined else {
        return Vec::new();
    };
    // Imports first (they're the likely fix for a known stdlib name),
    // then typo replacements (only when a HIR is available).
    let mut out = import_actions(undefined, uri, import_at);
    if let Some(hir) = hir {
        out.extend(suggest_replacements(undefined, range, uri, hir));
    }
    out
}

/// Extract the offending name from any of the E0002 phrasings:
/// "Undefined variable: X", "Undefined function: X", "`X` is not in scope".
fn parse_undefined_name(message: &str) -> Option<String> {
    for tag in ["Undefined variable:", "Undefined function:"] {
        if let Some((_, rest)) = message.split_once(tag) {
            let name = rest.trim().trim_matches(['\'', '`']).trim();
            if !name.is_empty() {
                return Some(name.to_string());
            }
        }
    }
    if message.contains("is not in scope") {
        // "`X` is not in scope" — the backticked first token.
        let start = message.find('`')? + 1;
        let end = message[start..].find('`')? + start;
        let name = message[start..end].trim();
        if !name.is_empty() {
            return Some(name.to_string());
        }
    }
    None
}

/// Offer `use std::…::Name;` quick fixes for every stdlib export that
/// matches `name`. The path is the full metadata module path with `/`
/// rewritten to `::` — identical to the compiler's own diagnostic
/// hint, so the inserted import always resolves.
fn import_actions(name: &str, uri: &Url, import_at: Position) -> Vec<CodeAction> {
    let meta = stdlib();
    let mut targets: Vec<(&'static str, String)> = Vec::new();
    if let Some((path, _)) = meta.find_class_any_module(name) {
        targets.push(("class", path.to_string()));
    }
    if let Some((path, _)) = meta.find_trait_any_module(name) {
        targets.push(("trait", path.to_string()));
    }
    for module in &meta.modules {
        if module.hir.functions.iter().any(|f| f.name == name) {
            targets.push(("function", module.path.clone()));
        }
        if module.hir.types.iter().any(|t| t.name == name) {
            targets.push(("type", module.path.clone()));
        }
    }
    targets.sort();
    targets.dedup();

    targets
        .into_iter()
        .enumerate()
        .map(|(i, (kind, path))| import_action(uri, import_at, name, kind, &path, i == 0))
        .collect()
}

fn import_action(
    uri: &Url,
    at: Position,
    name: &str,
    kind: &str,
    module_path: &str,
    preferred: bool,
) -> CodeAction {
    let mut changes = HashMap::new();
    changes.insert(
        uri.clone(),
        vec![TextEdit {
            range: Range { start: at, end: at },
            new_text: imports::use_line(module_path, name),
        }],
    );
    let use_path = module_use_path(module_path);
    CodeAction {
        title: format!("Import `{name}` ({kind}) from `{use_path}`"),
        kind: Some(CodeActionKind::QUICKFIX),
        diagnostics: None,
        edit: Some(WorkspaceEdit {
            changes: Some(changes),
            document_changes: None,
            change_annotations: None,
        }),
        command: None,
        is_preferred: Some(preferred),
        disabled: None,
        data: None,
    }
}

fn suggest_replacements(
    undefined: &str,
    range: Range,
    uri: &Url,
    hir: &HirProgram,
) -> Vec<CodeAction> {
    let mut candidates: Vec<(usize, String)> = Vec::new();
    for f in &hir.functions {
        if naming::is_synthetic_function(&f.name) {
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
        mem::swap(&mut prev, &mut curr);
    }
    prev[m]
}
