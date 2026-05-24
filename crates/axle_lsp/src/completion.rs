//! `textDocument/completion` handler.
//!
//! Baseline: merge three fixed sources into a single list,
//! regardless of cursor context. Context-aware filtering (member
//! access after `.`, scoped path after `::`, etc.) lives in a
//! future phase once the HIR carries enough cursor-adjacent info.
//!
//! - **Keywords** — the Axle prelude: `let`, `fn`, `class`, etc.
//! - **Stdlib exports** — every function + type from
//!   [`StdlibMetadata::modules`].
//! - **User HIR** — every top-level function + user type declared
//!   in the document being edited.

use crate::document::Document;
use crate::stdlib::stdlib;
use axle_hir::{HirProgram, HirTypeDef};
use tower_lsp::lsp_types::{CompletionItem, CompletionItemKind};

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
];

pub fn items(doc: &Document) -> Vec<CompletionItem> {
    let mut out: Vec<CompletionItem> = KEYWORDS
        .iter()
        .map(|k| CompletionItem {
            label: (*k).into(),
            kind: Some(CompletionItemKind::KEYWORD),
            detail: None,
            ..Default::default()
        })
        .collect();

    for module in &stdlib().modules {
        for f in &module.hir.functions {
            out.push(CompletionItem {
                label: f.name.clone(),
                kind: Some(CompletionItemKind::FUNCTION),
                detail: Some(format!(
                    "{} · stdlib {}",
                    describe_signature(f),
                    module.path
                )),
                ..Default::default()
            });
        }
        for t in &module.hir.types {
            out.push(CompletionItem {
                label: t.name.clone(),
                kind: Some(CompletionItemKind::STRUCT),
                detail: Some(format!("stdlib {}", module.path)),
                ..Default::default()
            });
        }
        for c in &module.hir.classes {
            out.push(CompletionItem {
                label: c.name.clone(),
                kind: Some(CompletionItemKind::CLASS),
                detail: Some(format!("stdlib {}", module.path)),
                ..Default::default()
            });
        }
    }

    if let Some(report) = &doc.report {
        if let Some(analysis) = &report.analysis {
            append_user_symbols(&mut out, &analysis.hir);
        }
    }

    out
}

fn append_user_symbols(out: &mut Vec<CompletionItem>, hir: &HirProgram) {
    for f in &hir.functions {
        // Skip synthetic ctors / dtors — they're exposed via
        // `new`, not as bare names.
        if f.name.contains("::__") {
            continue;
        }
        out.push(CompletionItem {
            label: f.name.clone(),
            kind: Some(CompletionItemKind::FUNCTION),
            detail: Some(format!(
                "fn {}({}) : {}",
                f.name,
                f.params
                    .iter()
                    .map(|p| format!("{}: {}", p.name, crate::hover::format_type(&p.ty, hir)))
                    .collect::<Vec<_>>()
                    .join(", "),
                crate::hover::format_type(&f.return_type, hir),
            )),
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

fn describe_signature(f: &axle_hir::stdlib_metadata::HirFunctionExport) -> String {
    let params: Vec<_> = f.params.iter().map(format_type_ref).collect();
    format!(
        "fn {}({}) : {}",
        f.name,
        params.join(", "),
        format_type_ref(&f.return_type),
    )
}

fn format_type_ref(t: &axle_hir::stdlib_metadata::HirTypeRef) -> String {
    use axle_hir::stdlib_metadata::HirTypeRef::*;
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
        // Owning heap pointer is the default — render the bare
        // inner so the spelling matches the source.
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
