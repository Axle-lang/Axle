//! Bare-identifier, type-position, and `new`-position completion: the
//! in-scope symbols, user declarations, keywords, snippets, and the
//! stdlib surface (with auto-import edits).

use super::import::describe_export_signature;
use super::{current_analysis, dedup_by_label, doc_markup, names_analysis, rank, ranked};
use crate::document::Document;
use crate::imports::module_use_path;
use crate::stdlib::stdlib;
use axle_diagnostics::SourceId;
use axle_hir::{naming, HirFunction, HirProgram, HirTypeDef};
use std::collections::HashSet;
use tower_lsp::lsp_types::{
    CompletionItem, CompletionItemKind, InsertTextFormat, Position, Range, TextEdit,
};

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
    // Stdlib types/classes (visible without `use` for the prelude
    // set — we don't filter here; the editor's fuzzy filter does).
    for module in &stdlib().modules {
        let detail = format!("stdlib {}", module_use_path(&module.path));
        for t in &module.hir.types {
            out.push(CompletionItem {
                label: t.name.clone(),
                kind: Some(CompletionItemKind::STRUCT),
                detail: Some(detail.clone()),
                ..Default::default()
            });
        }
        for c in &module.hir.classes {
            out.push(CompletionItem {
                label: c.name.clone(),
                kind: Some(CompletionItemKind::CLASS),
                detail: Some(detail.clone()),
                ..Default::default()
            });
        }
    }
    out
}

pub(super) fn new_position_items(doc: &Document) -> Vec<CompletionItem> {
    let mut out = Vec::new();
    if let Some(analysis) = names_analysis(doc) {
        for (_, def) in &analysis.hir.types {
            if let HirTypeDef::Class { name, .. } = def {
                out.push(CompletionItem {
                    label: name.clone(),
                    kind: Some(CompletionItemKind::CLASS),
                    ..Default::default()
                });
            }
        }
    }
    for module in &stdlib().modules {
        for c in &module.hir.classes {
            out.push(CompletionItem {
                label: c.name.clone(),
                kind: Some(CompletionItemKind::CLASS),
                detail: Some(format!("stdlib {}", module_use_path(&module.path))),
                ..Default::default()
            });
        }
    }
    out
}

/// `_prefix` (the partial word under the cursor) is intentionally unused:
/// the full candidate set is returned and the editor's own fuzzy filter
/// narrows it as the user types.
pub(super) fn bare_items(
    doc: &Document,
    _prefix: &str,
    offset: Option<u32>,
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
        append_user_symbols(&mut out, &analysis.hir);
    }

    // 3. Keywords + snippets — fuzzy-filtered by the editor on label.
    for k in KEYWORDS {
        out.push(ranked(
            CompletionItem {
                label: (*k).into(),
                kind: Some(CompletionItemKind::KEYWORD),
                ..Default::default()
            },
            rank::KEYWORD,
        ));
    }
    out.extend(
        snippet_items()
            .into_iter()
            .map(|i| ranked(i, rank::SNIPPET)),
    );

    // 4. Stdlib surface — every top-level export, lowest priority.
    //    A class / type that isn't auto-visible and isn't already
    //    imported carries an auto-import edit, so accepting it both
    //    completes the name and inserts the `use`.
    let import_ctx = ImportCtx {
        at: crate::imports::insert_position(&doc.rope),
        imported: crate::imports::imported_names(&doc.rope),
    };
    append_stdlib_prelude(&mut out, &import_ctx);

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
fn append_stdlib_prelude(out: &mut Vec<CompletionItem>, ctx: &ImportCtx) {
    for module in &stdlib().modules {
        let module_path = module_use_path(&module.path);
        for f in &module.hir.functions {
            // Skip mangled class methods (`Class.method`); they only
            // show up via `.` completion on a receiver.
            if f.name.contains(naming::LLVM_SEP) {
                continue;
            }
            out.push(ranked(
                CompletionItem {
                    label: f.name.clone(),
                    kind: Some(CompletionItemKind::FUNCTION),
                    detail: Some(format!(
                        "{} · stdlib {}",
                        describe_export_signature(f),
                        module_path
                    )),
                    documentation: doc_markup(&f.doc),
                    ..Default::default()
                },
                rank::STDLIB,
            ));
        }
        for t in &module.hir.types {
            let edits = auto_import_edit(ctx, &module.path, &t.name);
            out.push(ranked(
                CompletionItem {
                    label: t.name.clone(),
                    kind: Some(CompletionItemKind::STRUCT),
                    detail: Some(stdlib_detail("type", &module_path, edits.is_some())),
                    documentation: doc_markup(&t.doc),
                    additional_text_edits: edits,
                    ..Default::default()
                },
                rank::STDLIB,
            ));
        }
        for c in &module.hir.classes {
            let edits = auto_import_edit(ctx, &module.path, &c.name);
            out.push(ranked(
                CompletionItem {
                    label: c.name.clone(),
                    kind: Some(CompletionItemKind::CLASS),
                    detail: Some(stdlib_detail("class", &module_path, edits.is_some())),
                    documentation: doc_markup(&c.doc),
                    additional_text_edits: edits,
                    ..Default::default()
                },
                rank::STDLIB,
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
            rank::LOCAL,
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
                rank::LOCAL,
            ));
        }
    }
}

/// The user function whose declaration-plus-body encloses `offset`.
/// The function's own `span` covers only the header, so the range is
/// widened to the body block's end (which spans the closing `}`).
fn enclosing_function(hir: &HirProgram, source_id: SourceId, offset: u32) -> Option<&HirFunction> {
    let mut best: Option<(&HirFunction, u32)> = None;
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
    }
    best.map(|(f, _)| f)
}

/// Keywords proposed by bare-identifier completion. A *curated* subset
/// of the lexer's keyword set (internal / exotic keywords are left out
/// on purpose); every entry must still be a real lexer keyword — the
/// test below feeds each one to `axle_lexer::tokenize` so a renamed or
/// removed keyword breaks the build instead of completing to a spelling
/// the parser rejects.
const KEYWORDS: &[&str] = &[
    "let",
    "const",
    "fn",
    "return",
    "if",
    "else",
    "while",
    "do",
    "for",
    "in",
    "of",
    "break",
    "continue",
    "class",
    "struct",
    "enum",
    "interface",
    "extends",
    "implements",
    "throw",
    "throws",
    "try",
    "catch",
    "finally",
    "new",
    "null",
    "true",
    "false",
    "this",
    "async",
    "await",
    "spawn",
    "match",
    "mut",
    "own",
    "shared",
    "public",
    "private",
    "protected",
    "static",
    "abstract",
    "readonly",
    "unsafe",
    "use",
    "defer",
];

fn snippet_items() -> Vec<CompletionItem> {
    fn snip(label: &str, body: &str, detail: &str) -> CompletionItem {
        CompletionItem {
            label: label.into(),
            kind: Some(CompletionItemKind::SNIPPET),
            detail: Some(detail.into()),
            insert_text: Some(body.into()),
            insert_text_format: Some(InsertTextFormat::SNIPPET),
            ..Default::default()
        }
    }
    vec![
        snip(
            "fn",
            "fn ${1:name}(${2}) : ${3:void} {\n\t$0\n}",
            "free function",
        ),
        snip(
            "class",
            "class ${1:Name} {\n\tconstructor() {\n\t\t$0\n\t}\n}",
            "class declaration",
        ),
        snip(
            "struct",
            "struct ${1:Name} {\n\t$0\n}",
            "struct declaration",
        ),
        snip("enum", "enum ${1:Name} {\n\t${2:Variant},\n}", "enum"),
        snip("for", "for ${1:i} in ${2:0..10} {\n\t$0\n}", "for-in loop"),
        snip("if", "if ${1:cond} {\n\t$0\n}", "if statement"),
        snip(
            "match",
            "match ${1:expr} {\n\t${2:pattern} => ${3:result},\n}",
            "match expression",
        ),
        snip("let", "let ${1:name} = ${0};", "let binding"),
    ]
}

fn append_user_symbols(out: &mut Vec<CompletionItem>, hir: &HirProgram) {
    for f in &hir.functions {
        if naming::is_synthetic_function(&f.name) {
            continue;
        }
        // Skip mangled method names — they show via `.` completion.
        if f.name.contains(naming::LLVM_SEP) {
            continue;
        }
        out.push(ranked(
            CompletionItem {
                label: f.name.clone(),
                kind: Some(CompletionItemKind::FUNCTION),
                detail: Some(crate::render::function_signature(hir, f)),
                ..Default::default()
            },
            rank::USER,
        ));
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
            rank::USER,
        ));
    }
}

/// The completion label + kind for a user type declaration — one
/// mapping shared by type-position and bare-identifier completion.
fn type_completion_entry(def: &HirTypeDef) -> (String, CompletionItemKind) {
    match def {
        HirTypeDef::Class { name, .. } => (name.clone(), CompletionItemKind::CLASS),
        HirTypeDef::Struct { name, .. } => (name.clone(), CompletionItemKind::STRUCT),
        HirTypeDef::Interface { name, .. } => (name.clone(), CompletionItemKind::INTERFACE),
        HirTypeDef::Enum { name, .. } => (name.clone(), CompletionItemKind::ENUM),
        HirTypeDef::Alias { name, .. } => (name.clone(), CompletionItemKind::CLASS),
    }
}

fn primitive_type_items() -> Vec<CompletionItem> {
    const PRIMITIVES: &[&str] = &[
        "i8", "i16", "i32", "i64", "u8", "u16", "u32", "u64", "f32", "f64", "bool", "char",
        "string", "void",
    ];
    PRIMITIVES
        .iter()
        .map(|p| CompletionItem {
            label: (*p).into(),
            kind: Some(CompletionItemKind::KEYWORD),
            ..Default::default()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn test_keywords_are_lexer_keywords_not_identifiers() {
        for k in super::KEYWORDS {
            let tokens = axle_lexer::tokenize(k).expect("completion keyword must lex");
            assert!(
                !matches!(tokens[0].token, axle_lexer::Token::Identifier(_)),
                "completion keyword `{k}` is not a lexer keyword"
            );
        }
    }
}
