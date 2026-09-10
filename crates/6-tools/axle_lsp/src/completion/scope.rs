//! Bare-identifier, type-position, and `new`-position completion: the
//! in-scope symbols, user declarations, keywords, snippets, and the
//! stdlib surface (with auto-import edits).

use std::collections::HashSet;

use tower_lsp::lsp_types::{CompletionItem, CompletionItemKind, Position, Range, TextEdit};

use axle_diagnostics::SourceId;
use axle_hir::stdlib_metadata::Visibility;
use axle_hir::{naming, HirFunction, HirProgram, HirTypeDef};

use super::import::describe_export_signature;
use super::type_ref::format_type_ref;
use super::{current_analysis, dedup_by_label, names_analysis, ranked, CompletionRank};
use crate::document::Document;
use crate::imports::module_use_path;
use crate::stdlib::stdlib;

pub(super) fn type_position_items(doc: &Document) -> Vec<CompletionItem> {
    let mut out = primitive_type_items();
    if let Some(analysis) = names_analysis(doc) {
        for (_, def) in &analysis.hir.types {
            let (label, kind) = type_completion_entry(def);
            out.push(CompletionItem {
                label,
                kind: Some(kind),
                ..Default::default()
            });
        }
    }
    // Stdlib types/classes: accepting one both completes the name and, when
    // it isn't prelude-auto-visible or already imported, inserts the `use`.
    let ctx = import_ctx(doc);
    for module in &stdlib().modules {
        let module_path = module_use_path(&module.path);
        for t in &module.hir.types {
            out.push(stdlib_type_item(
                &ctx,
                &module.path,
                &module_path,
                &t.name,
                CompletionItemKind::STRUCT,
                "type",
            ));
        }
        for c in &module.hir.classes {
            out.push(stdlib_type_item(
                &ctx,
                &module.path,
                &module_path,
                &c.name,
                CompletionItemKind::CLASS,
                "class",
            ));
        }
    }
    out
}

pub(super) fn new_position_items(doc: &Document) -> Vec<CompletionItem> {
    let mut out = Vec::new();
    if let Some(analysis) = names_analysis(doc) {
        for (_, def) in &analysis.hir.types {
            if let HirTypeDef::Class { name, .. } | HirTypeDef::Exception { name, .. } = def {
                out.push(CompletionItem {
                    label: name.clone(),
                    kind: Some(CompletionItemKind::CLASS),
                    ..Default::default()
                });
            }
        }
    }
    let ctx = import_ctx(doc);
    for module in &stdlib().modules {
        let module_path = module_use_path(&module.path);
        for c in &module.hir.classes {
            out.push(stdlib_type_item(
                &ctx,
                &module.path,
                &module_path,
                &c.name,
                CompletionItemKind::CLASS,
                "class",
            ));
        }
    }
    out
}

/// A stdlib type / class completion carrying an auto-import edit when the
/// name needs one. The single builder shared by bare-identifier, type, and
/// `new` position so every context imports the symbol the same way.
fn stdlib_type_item(
    ctx: &ImportCtx,
    raw_module_path: &str,
    module_path: &str,
    name: &str,
    kind: CompletionItemKind,
    kind_label: &str,
) -> CompletionItem {
    let edits = auto_import_edit(ctx, raw_module_path, name);
    // The doc text ships lazily: the item carries a `data` descriptor and
    // `completionItem/resolve` re-fetches the markup only for the item the
    // client highlights, keeping the (large) stdlib list lean.
    let data = match kind {
        CompletionItemKind::CLASS => super::class_data(raw_module_path, name),
        _ => super::type_data(raw_module_path, name),
    };
    CompletionItem {
        label: name.to_string(),
        kind: Some(kind),
        detail: Some(stdlib_detail(kind_label, module_path, edits.is_some())),
        data: Some(data),
        additional_text_edits: edits,
        ..Default::default()
    }
}

/// The auto-import context for `doc`: where a `use` line goes and what is
/// already in scope. Built once per completion request.
fn import_ctx(doc: &Document) -> ImportCtx {
    ImportCtx {
        at: crate::imports::insert_position(&doc.rope),
        imported: crate::imports::imported_names(&doc.rope),
    }
}

/// `_prefix` (the partial word under the cursor) is intentionally unused:
/// the full candidate set is returned and the editor's own fuzzy filter
/// narrows it as the user types.
pub(super) fn bare_items(
    doc: &Document,
    _prefix: &str,
    offset: Option<u32>,
    snippets: bool,
) -> Vec<CompletionItem> {
    let mut out = Vec::new();

    // 1. In-scope locals + parameters first — the most relevant items
    //    at any cursor. Needs current (offset-matching) analysis.
    if let (Some((analysis, source_id)), Some(off)) = (current_analysis(doc), offset) {
        append_scope_symbols(&mut out, &analysis.hir, source_id, off);
    }

    // 2. User-declared functions / types. Falls back to the last good
    //    analysis so these persist while the file is mid-edit.
    if let Some(analysis) = names_analysis(doc) {
        append_user_symbols(&mut out, &analysis.hir, snippets);
    }

    // 3. Keywords + snippets — fuzzy-filtered by the editor on label.
    for k in axle_lexer::KEYWORDS {
        out.push(ranked(
            CompletionItem {
                label: (*k).into(),
                kind: Some(CompletionItemKind::KEYWORD),
                ..Default::default()
            },
            CompletionRank::Keyword,
        ));
    }
    out.extend(super::snippets::items());

    // 4. Stdlib surface — every top-level export, lowest priority.
    //    A function / class / type that isn't auto-visible and isn't
    //    already imported carries an auto-import edit, so accepting it both
    //    completes the name and inserts the `use`.
    append_stdlib_prelude(&mut out, &import_ctx(doc), snippets);

    dedup_by_label(out)
}

/// Context for completion-driven auto-import: where a `use` line goes
/// and what's already in scope.
struct ImportCtx {
    at: Position,
    imported: HashSet<String>,
}

/// The `additionalTextEdits` that bring `name` from `module_path` into
/// scope, or `None` when it is prelude-auto-visible or already imported.
fn auto_import_edit(ctx: &ImportCtx, module_path: &str, name: &str) -> Option<Vec<TextEdit>> {
    if ctx.imported.contains(name) || stdlib().is_prelude_auto_visible(name) {
        return None;
    }
    Some(vec![TextEdit {
        range: Range {
            start: ctx.at,
            end: ctx.at,
        },
        new_text: crate::imports::use_line(module_path, name),
    }])
}

/// Append the stdlib surface (free functions, types, classes) from
/// every module, ranked below user code. Classes and types that need
/// an import carry an auto-import `additionalTextEdits`, with the
/// source module shown in the detail.
fn append_stdlib_prelude(out: &mut Vec<CompletionItem>, ctx: &ImportCtx, snippets: bool) {
    for module in &stdlib().modules {
        let module_path = module_use_path(&module.path);
        for f in &module.hir.functions {
            // Completion offers only the public surface — protected /
            // private exports aren't callable from user code.
            if f.visibility != Visibility::Public {
                continue;
            }
            // Skip mangled class methods (`Class.method`); they only
            // show up via `.` completion on a receiver.
            if f.name.contains(naming::LLVM_SEP) {
                continue;
            }
            // The export carries param types but no names; tab-stops are
            // the rendered type spellings so the call still guides edits.
            let placeholders: Vec<String> = f.params.iter().map(format_type_ref).collect();
            // A free function that isn't prelude-auto-visible needs its
            // `use` too — accepting `format(...)` imports it like a class.
            let edits = auto_import_edit(ctx, &module.path, &f.name);
            let detail = if edits.is_some() {
                format!(
                    "{} · {} (auto-import)",
                    describe_export_signature(f),
                    module_path
                )
            } else {
                format!("{} · stdlib {}", describe_export_signature(f), module_path)
            };
            let item = CompletionItem {
                label: f.name.clone(),
                kind: Some(CompletionItemKind::FUNCTION),
                detail: Some(detail),
                // Doc text ships lazily via `completionItem/resolve`.
                data: Some(super::fn_data(&module.path, &f.name)),
                additional_text_edits: edits,
                ..Default::default()
            };
            let item = super::with_return_type(item, &format_type_ref(&f.return_type));
            let item = super::apply_call_snippet(item, snippets, &f.name, &placeholders);
            out.push(ranked(item, CompletionRank::Stdlib));
        }
        for t in &module.hir.types {
            out.push(ranked(
                stdlib_type_item(
                    ctx,
                    &module.path,
                    &module_path,
                    &t.name,
                    CompletionItemKind::STRUCT,
                    "type",
                ),
                CompletionRank::Stdlib,
            ));
        }
        for c in &module.hir.classes {
            out.push(ranked(
                stdlib_type_item(
                    ctx,
                    &module.path,
                    &module_path,
                    &c.name,
                    CompletionItemKind::CLASS,
                    "class",
                ),
                CompletionRank::Stdlib,
            ));
        }
    }
}

/// Detail line for a stdlib class / type completion, flagging when
/// accepting it will also add the `use` import.
fn stdlib_detail(kind: &str, module_path: &str, auto_import: bool) -> String {
    if auto_import {
        format!("{kind} · {module_path} (auto-import)")
    } else {
        format!("{kind} · {module_path}")
    }
}

/// Append the parameters and the already-declared locals of the
/// function enclosing `offset`. Locals after the cursor are omitted —
/// they aren't in scope yet at the point of completion.
fn append_scope_symbols(
    out: &mut Vec<CompletionItem>,
    hir: &HirProgram,
    source_id: SourceId,
    offset: u32,
) {
    let Some(func) = enclosing_function(hir, source_id, offset) else {
        return;
    };
    for p in &func.params {
        if p.name == naming::SELF_PARAM_NAME {
            continue;
        }
        out.push(ranked(
            CompletionItem {
                label: p.name.clone(),
                kind: Some(CompletionItemKind::VARIABLE),
                detail: Some(format!(
                    "parameter : {}",
                    crate::render::render_type(hir, &p.ty)
                )),
                ..Default::default()
            },
            CompletionRank::Local,
        ));
    }
    for l in &func.locals {
        // Only locals already declared at the cursor are in scope.
        if l.span.source() == source_id && l.span.start() <= offset {
            out.push(ranked(
                CompletionItem {
                    label: l.name.clone(),
                    kind: Some(CompletionItemKind::VARIABLE),
                    detail: Some(format!(
                        "local : {}",
                        crate::render::render_type(hir, &l.ty)
                    )),
                    ..Default::default()
                },
                CompletionRank::Local,
            ));
        }
    }
}

/// The user function whose declaration-plus-body encloses `offset`.
/// The function's own `span` covers only the header, so the range is
/// widened to the body block's end (which spans the closing `}`).
///
/// When no function *strictly* contains the offset, falls back to the nearest
/// function starting at/before it. Completion runs against the debounced
/// (slightly stale) analysis, so a cursor on a line typed since that analysis
/// sits past the cached body end even though it's still inside the function in
/// the live buffer; without the fallback every in-scope local — including a
/// just-declared one — vanishes from completion the instant you move to a new
/// line.
fn enclosing_function(hir: &HirProgram, source_id: SourceId, offset: u32) -> Option<&HirFunction> {
    let mut best: Option<(&HirFunction, u32)> = None;
    let mut preceding: Option<(&HirFunction, u32)> = None;
    for f in &hir.functions {
        if f.span.source() != source_id || naming::is_synthetic_function(&f.name) {
            continue;
        }
        let start = f.span.start();
        let end = if f.body.span.source() == source_id {
            f.span.end().max(f.body.span.end())
        } else {
            f.span.end()
        };
        if start <= offset && offset <= end {
            let len = end - start;
            // Smallest enclosing range wins (handles nested functions).
            if best.is_none_or(|(_, best_len)| len < best_len) {
                best = Some((f, len));
            }
        }
        // Track the function starting closest before the cursor as the
        // stale-analysis fallback.
        if start <= offset && preceding.is_none_or(|(_, s)| start >= s) {
            preceding = Some((f, start));
        }
    }
    best.map(|(f, _)| f).or(preceding.map(|(f, _)| f))
}

fn append_user_symbols(out: &mut Vec<CompletionItem>, hir: &HirProgram, snippets: bool) {
    for f in &hir.functions {
        if naming::is_synthetic_function(&f.name) {
            continue;
        }
        // Skip mangled method names — they show via `.` completion.
        if f.name.contains(naming::LLVM_SEP) {
            continue;
        }
        let item = CompletionItem {
            label: f.name.clone(),
            kind: Some(CompletionItemKind::FUNCTION),
            detail: Some(crate::render::function_signature(hir, f)),
            ..Default::default()
        };
        let item = super::with_return_type(item, &crate::render::render_type(hir, &f.return_type));
        let item =
            super::apply_call_snippet(item, snippets, &f.name, &crate::render::param_names(hir, f));
        out.push(ranked(item, CompletionRank::User));
    }
    for (_, def) in &hir.types {
        let (label, kind) = type_completion_entry(def);
        out.push(ranked(
            CompletionItem {
                label,
                kind: Some(kind),
                detail: None,
                ..Default::default()
            },
            CompletionRank::User,
        ));
    }
}

/// The completion label + kind for a user type declaration — one
/// mapping shared by type-position and bare-identifier completion.
fn type_completion_entry(def: &HirTypeDef) -> (String, CompletionItemKind) {
    match def {
        HirTypeDef::Class { name, .. } | HirTypeDef::Exception { name, .. } => {
            (name.clone(), CompletionItemKind::CLASS)
        }
        HirTypeDef::Struct { name, .. } => (name.clone(), CompletionItemKind::STRUCT),
        HirTypeDef::Trait { name, .. } => (name.clone(), CompletionItemKind::INTERFACE),
        HirTypeDef::Enum { name, .. } => (name.clone(), CompletionItemKind::ENUM),
        HirTypeDef::Alias { name, .. } => (name.clone(), CompletionItemKind::CLASS),
    }
}

/// Primitive type spellings offered in type position. Derived from the
/// lexer SSOT (`primitive_ty::ALL` + the `void` return spelling) so the
/// set can never drift from the grammar — no hand-typed list of types
/// the compiler doesn't actually know.
fn primitive_type_items() -> Vec<CompletionItem> {
    use axle_lexer::token::{kw, primitive_ty};
    primitive_ty::ALL
        .iter()
        .copied()
        .chain(std::iter::once(kw::VOID))
        .map(|p| CompletionItem {
            label: p.into(),
            kind: Some(CompletionItemKind::KEYWORD),
            ..Default::default()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn test_keywords_are_lexer_keywords_not_identifiers() {
        for k in axle_lexer::KEYWORDS {
            let tokens = axle_lexer::tokenize(k).expect("completion keyword must lex");
            assert!(
                !matches!(tokens[0].token, axle_lexer::Token::Identifier(_)),
                "lexer keyword `{k}` lexes as an identifier — KEYWORDS drifted from the grammar"
            );
        }
    }
}
