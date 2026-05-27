//! `textDocument/completion` handler.
//!
//! Context-aware completion. The previous baseline returned *every*
//! keyword + every stdlib export + every user symbol on every
//! keystroke — unusable in practice. This module detects what the
//! cursor sits in (member access, scoped path, `use` path, type
//! position, bare identifier) and only proposes the items relevant
//! to that context.
//!
//! Detection lives in `detect_context` and is a lightweight scan of
//! the rope before the cursor — no re-lex / re-parse. Each context
//! is handled by a dedicated helper:
//!
//! - [`CompletionContext::AfterDot`]   → members of the receiver type
//! - [`CompletionContext::AfterScope`] → enum variants / module exports
//! - [`CompletionContext::InImport`]   → stdlib path segments + leaves
//! - [`CompletionContext::AfterColon`] → types only (let / param)
//! - [`CompletionContext::AfterNew`]   → user + stdlib class names
//! - [`CompletionContext::BareIdent`]  → keywords + scope symbols
//! - [`CompletionContext::InString`] / `InComment` → no completion

use crate::conversions::position_to_offset;
use crate::document::Document;
use crate::stdlib::stdlib;
use axle_hir::stdlib_metadata::{HirFunctionExport, HirTypeRef};
use axle_hir::{naming, HirExpr, HirProgram, HirType, HirTypeDef, HirVisit, TypeId};
use ropey::Rope;
use tower_lsp::lsp_types::{CompletionItem, CompletionItemKind, InsertTextFormat, Position};

// ─────────────────────────────────────────────────────────────────
// Public entry point
// ─────────────────────────────────────────────────────────────────

pub fn items(doc: &Document, pos: Position) -> Vec<CompletionItem> {
    let ctx = detect_context(&doc.rope, pos);
    match ctx {
        CompletionContext::InString | CompletionContext::InComment => Vec::new(),
        CompletionContext::AfterDot { receiver_end } => member_items(doc, receiver_end),
        CompletionContext::AfterScope { namespace_text } => scoped_items(doc, &namespace_text),
        CompletionContext::InImport { segments } => import_items(&segments),
        CompletionContext::AfterColon => type_position_items(doc),
        CompletionContext::AfterNew => new_position_items(doc),
        CompletionContext::BareIdent { prefix } => bare_items(doc, &prefix),
    }
}

// ─────────────────────────────────────────────────────────────────
// Context detection
// ─────────────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
pub enum CompletionContext {
    /// `receiver.|` — `receiver_end` is the byte offset of the `.`.
    AfterDot { receiver_end: u32 },
    /// `Namespace::|` — `namespace_text` is the segment immediately
    /// before `::`.
    AfterScope { namespace_text: String },
    /// `use a::b::|` — `segments` is the already-typed path
    /// components (`["std", "io"]` for `use std::io::|`).
    InImport { segments: Vec<String> },
    /// `let x : |` / `fn f(x : |` — type position.
    AfterColon,
    /// `new |`
    AfterNew,
    /// Plain identifier in expression position. `prefix` is the
    /// partial word the user already typed.
    BareIdent { prefix: String },
    /// Inside a string literal — suppress completion.
    InString,
    /// Inside a comment — suppress completion.
    InComment,
}

fn detect_context(rope: &Rope, pos: Position) -> CompletionContext {
    let Some(offset) = position_to_offset(rope, pos) else {
        return CompletionContext::BareIdent {
            prefix: String::new(),
        };
    };
    let line_idx = pos.line as usize;
    let line_start = rope.line_to_byte(line_idx);
    let prefix_text = rope.byte_slice(line_start..offset as usize).to_string();

    // Comment / string detection on this line — `//` outside a
    // string wins; otherwise count unescaped `"` for in-string.
    if in_line_comment(&prefix_text) {
        return CompletionContext::InComment;
    }
    if in_open_string(&prefix_text) {
        return CompletionContext::InString;
    }

    let trimmed = prefix_text.trim_start();

    // `use foo::bar::|` — back-scan the line for a leading `use `
    // (after optional whitespace).
    if let Some(rest) = trimmed.strip_prefix("use ") {
        let rest = rest.trim_start();
        let segments = split_use_segments(rest);
        return CompletionContext::InImport { segments };
    }

    // Trailing-token analysis.
    let bytes = prefix_text.as_bytes();
    let n = bytes.len();

    // `::` immediately before the cursor → scoped path.
    if n >= 2 && bytes[n - 1] == b':' && bytes[n - 2] == b':' {
        let head = &prefix_text[..n - 2];
        let ns = trailing_identifier(head);
        if !ns.is_empty() {
            return CompletionContext::AfterScope { namespace_text: ns };
        }
    }

    // `.` immediately before the cursor (and not part of a number).
    if n >= 1 && bytes[n - 1] == b'.' {
        // Skip `..` and `...` (range / spread operators).
        if n >= 2 && bytes[n - 2] == b'.' {
            // fall through to default
        } else {
            return CompletionContext::AfterDot {
                receiver_end: (offset as usize - 1) as u32,
            };
        }
    }

    // Identifier prefix at the cursor — split off the partial word.
    let prefix = trailing_identifier(&prefix_text);

    // `new ` or `new Pref` → AfterNew (only when prefix is short).
    let before_prefix_len = prefix_text.len() - prefix.len();
    let before_prefix = &prefix_text[..before_prefix_len];
    if before_prefix.trim_end().ends_with("new") {
        return CompletionContext::AfterNew;
    }

    // `: ` (type position) — but not `::` which was handled above.
    // Walk back past whitespace; the previous non-ws char must be `:`
    // and the one before that must NOT also be `:`.
    let trimmed_before = before_prefix.trim_end();
    let tb = trimmed_before.as_bytes();
    if !tb.is_empty() && tb[tb.len() - 1] == b':' {
        let prev2 = tb.get(tb.len().wrapping_sub(2)).copied();
        if prev2 != Some(b':') {
            return CompletionContext::AfterColon;
        }
    }

    CompletionContext::BareIdent { prefix }
}

fn in_line_comment(line_prefix: &str) -> bool {
    let bytes = line_prefix.as_bytes();
    let mut i = 0;
    let mut in_string = false;
    while i + 1 < bytes.len() {
        match bytes[i] {
            b'"' if !is_escaped(bytes, i) => in_string = !in_string,
            b'/' if !in_string && bytes[i + 1] == b'/' => return true,
            _ => {}
        }
        i += 1;
    }
    false
}

fn in_open_string(line_prefix: &str) -> bool {
    let bytes = line_prefix.as_bytes();
    let mut open = false;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'"' && !is_escaped(bytes, i) {
            open = !open;
        }
        i += 1;
    }
    open
}

fn is_escaped(bytes: &[u8], i: usize) -> bool {
    let mut count = 0;
    let mut j = i;
    while j > 0 && bytes[j - 1] == b'\\' {
        count += 1;
        j -= 1;
    }
    count % 2 == 1
}

fn trailing_identifier(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut start = bytes.len();
    while start > 0 {
        let c = bytes[start - 1];
        if c.is_ascii_alphanumeric() || c == b'_' {
            start -= 1;
        } else {
            break;
        }
    }
    text[start..].to_string()
}

fn split_use_segments(rest: &str) -> Vec<String> {
    // Trim trailing partial segment if present so the caller can
    // resolve the *parent* path; the partial word is implicitly used
    // as a client-side filter.
    let cleaned = rest.trim_end();
    if cleaned.is_empty() {
        return Vec::new();
    }
    let parts: Vec<&str> = cleaned.split("::").collect();
    let mut segs: Vec<String> = parts.iter().map(|s| s.trim().to_string()).collect();
    // If the cursor is mid-typing a fresh segment after `::`, the
    // last entry is empty — drop it so the parent path is exact.
    if segs.last().map(|s| s.is_empty()).unwrap_or(false) {
        segs.pop();
    } else if !rest.ends_with("::") {
        // Cursor sits inside a partial segment — drop it so the
        // parent is the path up to (but not including) that segment.
        segs.pop();
    }
    segs
}

// ─────────────────────────────────────────────────────────────────
// Handlers per context
// ─────────────────────────────────────────────────────────────────

fn member_items(doc: &Document, receiver_end: u32) -> Vec<CompletionItem> {
    let Some(report) = &doc.report else {
        return Vec::new();
    };
    let Some(analysis) = &report.analysis else {
        return Vec::new();
    };
    // Locate the HirExpr whose span.end() == receiver_end.
    let mut finder = ExprByEndFinder {
        target_end: receiver_end,
        source: report.source_id,
        found: None,
    };
    axle_hir::walk_hir_program(&mut finder, &analysis.hir);
    let Some(recv) = finder.found else {
        return Vec::new();
    };
    items_for_type(&recv.ty, &analysis.hir)
}

fn items_for_type(ty: &HirType, hir: &HirProgram) -> Vec<CompletionItem> {
    let mut out = Vec::new();
    match ty {
        HirType::User(id) => collect_user_type_members(*id, hir, &mut out, 0),
        HirType::String => collect_string_methods(&mut out),
        HirType::HeapOwned(inner) | HirType::HeapShared(inner) | HirType::Borrow(inner) => {
            return items_for_type(inner, hir)
        }
        HirType::Nullable(inner) => return items_for_type(inner, hir),
        _ => {}
    }
    out
}

fn collect_user_type_members(
    id: TypeId,
    hir: &HirProgram,
    out: &mut Vec<CompletionItem>,
    depth: u32,
) {
    // Inheritance walk cap — guards against malformed cycles.
    if depth > 8 {
        return;
    }
    let Some((_, def)) = hir.types.get(id.0 as usize) else {
        return;
    };
    match def {
        HirTypeDef::Class {
            fields,
            methods,
            base,
            interfaces,
            ..
        } => {
            for f in fields {
                out.push(CompletionItem {
                    label: f.name.clone(),
                    kind: Some(CompletionItemKind::FIELD),
                    detail: Some(crate::hover::format_type(&f.ty, hir)),
                    ..Default::default()
                });
            }
            for &fid in methods {
                let Some(f) = hir.functions.get(fid.0 as usize) else {
                    continue;
                };
                if naming::is_synthetic_function(&f.name) {
                    continue;
                }
                let bare = bare_method_name(&f.name);
                out.push(CompletionItem {
                    label: bare.to_string(),
                    kind: Some(CompletionItemKind::METHOD),
                    detail: Some(format_user_function_sig(f, hir)),
                    ..Default::default()
                });
            }
            if let Some(base_id) = base {
                collect_user_type_members(*base_id, hir, out, depth + 1);
            }
            for iface in interfaces {
                collect_user_type_members(*iface, hir, out, depth + 1);
            }
        }
        HirTypeDef::Struct { fields, .. } => {
            for f in fields {
                out.push(CompletionItem {
                    label: f.name.clone(),
                    kind: Some(CompletionItemKind::FIELD),
                    detail: Some(crate::hover::format_type(&f.ty, hir)),
                    ..Default::default()
                });
            }
        }
        HirTypeDef::Interface {
            methods, extends, ..
        } => {
            for m in methods {
                out.push(CompletionItem {
                    label: m.name.clone(),
                    kind: Some(CompletionItemKind::METHOD),
                    detail: Some(format!(
                        "({}) : {}",
                        m.params
                            .iter()
                            .map(|p| crate::hover::format_type(&p.ty, hir))
                            .collect::<Vec<_>>()
                            .join(", "),
                        crate::hover::format_type(&m.return_type, hir)
                    )),
                    ..Default::default()
                });
            }
            for ext in extends {
                collect_user_type_members(*ext, hir, out, depth + 1);
            }
        }
        HirTypeDef::Enum { .. } | HirTypeDef::Alias { .. } => {}
    }
}

fn bare_method_name(qualified: &str) -> &str {
    // HIR method keys are `Class::method` (or `Class.method` after
    // mangling in a few paths). Strip the prefix so the editor sees
    // `method`, not `Class::method`.
    if let Some((_, rest)) = qualified.rsplit_once(naming::LLVM_SEP) {
        return rest;
    }
    if let Some((_, rest)) = qualified.rsplit_once("::") {
        return rest;
    }
    qualified
}

fn collect_string_methods(out: &mut Vec<CompletionItem>) {
    // Primitive `string` receivers route to `stringX` free fns in
    // sema — mirror the surface here so `"x".|` proposes them.
    const NAMES: &[(&str, &str, &str)] = &[
        ("length", "()", "i32"),
        ("isEmpty", "()", "bool"),
        ("isBlank", "()", "bool"),
        ("substring", "(start: i32, end: i32)", "string"),
        ("substringFrom", "(start: i32)", "string"),
        ("trim", "()", "string"),
        ("trimStart", "()", "string"),
        ("trimEnd", "()", "string"),
        ("toLowerCase", "()", "string"),
        ("toUpperCase", "()", "string"),
        ("startsWith", "(s: string)", "bool"),
        ("endsWith", "(s: string)", "bool"),
        ("contains", "(s: string)", "bool"),
        ("indexOf", "(s: string)", "i32"),
        ("lastIndexOf", "(s: string)", "i32"),
        ("replace", "(old: string, new: string)", "string"),
        ("repeat", "(n: i32)", "string"),
        ("concat", "(s: string)", "string"),
        ("reverse", "()", "string"),
        ("equals", "(other: string)", "bool"),
        ("equalsIgnoreCase", "(other: string)", "bool"),
        ("compareTo", "(other: string)", "i32"),
        ("charAt", "(i: i32)", "i32"),
        ("charCodeAt", "(i: i32)", "i32"),
        ("byteAt", "(i: i32)", "i32"),
        ("padStart", "(len: i32, ch: string)", "string"),
        ("padEnd", "(len: i32, ch: string)", "string"),
        ("hashCode", "()", "i32"),
    ];
    for (name, sig, ret) in NAMES {
        out.push(CompletionItem {
            label: (*name).into(),
            kind: Some(CompletionItemKind::METHOD),
            detail: Some(format!("{} : {}", sig, ret)),
            ..Default::default()
        });
    }
}

fn scoped_items(doc: &Document, namespace_text: &str) -> Vec<CompletionItem> {
    let mut out = Vec::new();
    if let Some(report) = &doc.report {
        if let Some(analysis) = &report.analysis {
            // Look up by simple name in user types.
            for (_, def) in &analysis.hir.types {
                let (name, is_enum, variants_or_methods): (&str, bool, Vec<CompletionItem>) =
                    match def {
                        HirTypeDef::Enum { name, variants, .. } => (
                            name.as_str(),
                            true,
                            variants
                                .iter()
                                .map(|v| CompletionItem {
                                    label: v.name.clone(),
                                    kind: Some(CompletionItemKind::ENUM_MEMBER),
                                    ..Default::default()
                                })
                                .collect(),
                        ),
                        _ => continue,
                    };
                if name == namespace_text {
                    out.extend(variants_or_methods);
                    let _ = is_enum;
                    return out;
                }
            }
        }
    }
    // Fallback: stdlib namespace exports (e.g. `Console::|` on the
    // stdlib `Console` class — proposes its static-style methods).
    for module in &stdlib().modules {
        for cls in &module.hir.classes {
            if cls.name == namespace_text {
                for m in &cls.methods {
                    if naming::is_synthetic_function(m) {
                        continue;
                    }
                    let bare = bare_method_name(m);
                    out.push(CompletionItem {
                        label: bare.to_string(),
                        kind: Some(CompletionItemKind::METHOD),
                        ..Default::default()
                    });
                }
                return out;
            }
        }
    }
    out
}

fn import_items(segments: &[String]) -> Vec<CompletionItem> {
    // The stdlib metadata uses `/` as path separator
    // (`"std/io"`) but the source surface uses `::`
    // (`use std::io::…`). Convert here.
    let prefix_path: String = segments.join("/");
    let mut seen_modules = std::collections::HashSet::new();
    let mut out = Vec::new();

    for module in &stdlib().modules {
        // Exact module match → list its exports as leaves.
        if module.path == prefix_path {
            for f in &module.hir.functions {
                // Skip non-public functions if we can tell.
                out.push(CompletionItem {
                    label: f.name.clone(),
                    kind: Some(CompletionItemKind::FUNCTION),
                    detail: Some(describe_export_signature(f)),
                    ..Default::default()
                });
            }
            for t in &module.hir.types {
                out.push(CompletionItem {
                    label: t.name.clone(),
                    kind: Some(CompletionItemKind::STRUCT),
                    detail: Some(format!("stdlib {}", module.path.replace('/', "::"))),
                    ..Default::default()
                });
            }
            for c in &module.hir.classes {
                out.push(CompletionItem {
                    label: c.name.clone(),
                    kind: Some(CompletionItemKind::CLASS),
                    detail: Some(format!("stdlib {}", module.path.replace('/', "::"))),
                    ..Default::default()
                });
            }
            continue;
        }
        // Child match → propose the next segment as a sub-module.
        let parent = if prefix_path.is_empty() {
            String::new()
        } else {
            format!("{}/", prefix_path)
        };
        if module.path.starts_with(&parent) && module.path.len() > parent.len() {
            let tail = &module.path[parent.len()..];
            let next = tail.split('/').next().unwrap_or("");
            if !next.is_empty() && seen_modules.insert(next.to_string()) {
                out.push(CompletionItem {
                    label: next.to_string(),
                    kind: Some(CompletionItemKind::MODULE),
                    detail: Some(format!("module {}", parent.replace('/', "::") + next)),
                    ..Default::default()
                });
            }
        }
    }
    out
}

fn describe_export_signature(f: &HirFunctionExport) -> String {
    let params: Vec<_> = f.params.iter().map(format_type_ref).collect();
    format!(
        "fn {}({}) : {}",
        f.name,
        params.join(", "),
        format_type_ref(&f.return_type),
    )
}

fn type_position_items(doc: &Document) -> Vec<CompletionItem> {
    let mut out = primitive_type_items();
    if let Some(report) = &doc.report {
        if let Some(analysis) = &report.analysis {
            for (_, def) in &analysis.hir.types {
                let (label, kind) = match def {
                    HirTypeDef::Class { name, .. } => (name.clone(), CompletionItemKind::CLASS),
                    HirTypeDef::Struct { name, .. } => (name.clone(), CompletionItemKind::STRUCT),
                    HirTypeDef::Interface { name, .. } => {
                        (name.clone(), CompletionItemKind::INTERFACE)
                    }
                    HirTypeDef::Enum { name, .. } => (name.clone(), CompletionItemKind::ENUM),
                    HirTypeDef::Alias { name, .. } => (name.clone(), CompletionItemKind::CLASS),
                };
                out.push(CompletionItem {
                    label,
                    kind: Some(kind),
                    ..Default::default()
                });
            }
        }
    }
    // Stdlib types/classes (visible without `use` for the prelude
    // set — we don't filter here; the editor's fuzzy filter does).
    for module in &stdlib().modules {
        for t in &module.hir.types {
            out.push(CompletionItem {
                label: t.name.clone(),
                kind: Some(CompletionItemKind::STRUCT),
                detail: Some(format!("stdlib {}", module.path.replace('/', "::"))),
                ..Default::default()
            });
        }
        for c in &module.hir.classes {
            out.push(CompletionItem {
                label: c.name.clone(),
                kind: Some(CompletionItemKind::CLASS),
                detail: Some(format!("stdlib {}", module.path.replace('/', "::"))),
                ..Default::default()
            });
        }
    }
    out
}

fn new_position_items(doc: &Document) -> Vec<CompletionItem> {
    let mut out = Vec::new();
    if let Some(report) = &doc.report {
        if let Some(analysis) = &report.analysis {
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
    }
    for module in &stdlib().modules {
        for c in &module.hir.classes {
            out.push(CompletionItem {
                label: c.name.clone(),
                kind: Some(CompletionItemKind::CLASS),
                detail: Some(format!("stdlib {}", module.path.replace('/', "::"))),
                ..Default::default()
            });
        }
    }
    out
}

fn bare_items(doc: &Document, _prefix: &str) -> Vec<CompletionItem> {
    let mut out = Vec::new();

    // Keywords first — editor fuzzy-filters on label.
    for k in KEYWORDS {
        out.push(CompletionItem {
            label: (*k).into(),
            kind: Some(CompletionItemKind::KEYWORD),
            ..Default::default()
        });
    }

    // Snippets.
    out.extend(snippet_items());

    // User symbols.
    if let Some(report) = &doc.report {
        if let Some(analysis) = &report.analysis {
            append_user_symbols(&mut out, &analysis.hir);
        }
    }

    // Stdlib prelude — every top-level export. Filtering down by
    // the user prefix is left to the editor.
    for module in &stdlib().modules {
        for f in &module.hir.functions {
            // Skip mangled class methods (`Class.method`); they only
            // show up via `.` completion on a receiver.
            if f.name.contains(naming::LLVM_SEP) {
                continue;
            }
            out.push(CompletionItem {
                label: f.name.clone(),
                kind: Some(CompletionItemKind::FUNCTION),
                detail: Some(format!(
                    "{} · stdlib {}",
                    describe_export_signature(f),
                    module.path.replace('/', "::")
                )),
                ..Default::default()
            });
        }
        for t in &module.hir.types {
            out.push(CompletionItem {
                label: t.name.clone(),
                kind: Some(CompletionItemKind::STRUCT),
                detail: Some(format!("stdlib {}", module.path.replace('/', "::"))),
                ..Default::default()
            });
        }
        for c in &module.hir.classes {
            out.push(CompletionItem {
                label: c.name.clone(),
                kind: Some(CompletionItemKind::CLASS),
                detail: Some(format!("stdlib {}", module.path.replace('/', "::"))),
                ..Default::default()
            });
        }
    }

    out
}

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
    "self",
    "async",
    "await",
    "spawn",
    "match",
    "mut",
    "own",
    "shared",
    "pub",
    "private",
    "protected",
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
        out.push(CompletionItem {
            label: f.name.clone(),
            kind: Some(CompletionItemKind::FUNCTION),
            detail: Some(format_user_function_sig(f, hir)),
            ..Default::default()
        });
    }
    for (_, def) in &hir.types {
        let (label, kind) = match def {
            HirTypeDef::Class { name, .. } => (name.clone(), CompletionItemKind::CLASS),
            HirTypeDef::Struct { name, .. } => (name.clone(), CompletionItemKind::STRUCT),
            HirTypeDef::Interface { name, .. } => (name.clone(), CompletionItemKind::INTERFACE),
            HirTypeDef::Enum { name, .. } => (name.clone(), CompletionItemKind::ENUM),
            HirTypeDef::Alias { name, .. } => (name.clone(), CompletionItemKind::CLASS),
        };
        out.push(CompletionItem {
            label,
            kind: Some(kind),
            detail: None,
            ..Default::default()
        });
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

fn format_user_function_sig(f: &axle_hir::HirFunction, hir: &HirProgram) -> String {
    let params: Vec<_> = f
        .params
        .iter()
        .map(|p| format!("{}: {}", p.name, crate::hover::format_type(&p.ty, hir)))
        .collect();
    format!(
        "fn {}({}) : {}",
        f.name,
        params.join(", "),
        crate::hover::format_type(&f.return_type, hir),
    )
}

fn format_type_ref(t: &HirTypeRef) -> String {
    use HirTypeRef::*;
    match t {
        Void => "void".into(),
        Bool => "bool".into(),
        I8 => "i8".into(),
        I16 => "i16".into(),
        I32 => "i32".into(),
        I64 => "i64".into(),
        F32 => "f32".into(),
        F64 => "f64".into(),
        Char => "char".into(),
        String => "string".into(),
        User(name) => name.clone(),
        HeapOwned(inner) => format_type_ref(inner),
        HeapShared(inner) => format!("Shared<{}>", format_type_ref(inner)),
        ArenaRef(inner) => format!("arena<{}>", format_type_ref(inner)),
        Borrow(inner) => format!("&{}", format_type_ref(inner)),
        Nullable(inner) => format!("{}?", format_type_ref(inner)),
        Array { elem, size } => match size {
            Some(n) => format!("[{}; {}]", format_type_ref(elem), n),
            None => format!("[{}]", format_type_ref(elem)),
        },
        Tuple(parts) => {
            let inner: Vec<_> = parts.iter().map(format_type_ref).collect();
            format!("({})", inner.join(", "))
        }
        Range(inner) => format!("Range<{}>", format_type_ref(inner)),
        Future(inner) => format!("Future<{}>", format_type_ref(inner)),
        AsyncFuture(inner) => format!("AsyncFuture<{}>", format_type_ref(inner)),
        Ptr(None) => "ptr".into(),
        Ptr(Some(inner)) => format!("ptr<{}>", format_type_ref(inner)),
        TypeParam(idx) => format!("T{idx}"),
    }
}

// ─────────────────────────────────────────────────────────────────
// HIR walkers
// ─────────────────────────────────────────────────────────────────

/// Find the smallest HirExpr whose span ends exactly at
/// `target_end` and belongs to `source`. Used to resolve the
/// "receiver" expression in `receiver.|`.
struct ExprByEndFinder {
    target_end: u32,
    source: axle_diagnostics::SourceId,
    found: Option<HirExpr>,
}

impl HirVisit for ExprByEndFinder {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if expr.span.source() == self.source && expr.span.end() == self.target_end {
            // Prefer the deepest match (smallest span).
            match &self.found {
                None => self.found = Some(expr.clone()),
                Some(cur) => {
                    if expr.span.start() > cur.span.start() {
                        self.found = Some(expr.clone());
                    }
                }
            }
        }
        axle_hir::walk_hir_expr(self, expr);
    }
}
