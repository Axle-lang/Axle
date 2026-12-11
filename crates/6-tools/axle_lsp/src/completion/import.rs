//! Completion inside a `use a::b::|` path: stdlib module paths + symbols,
//! and the project's own local module folders / files.

use std::collections::HashSet;
use std::fs;
use std::path::Path;

use tower_lsp::lsp_types::{CompletionItem, CompletionItemKind};

use axle_hir_core::naming;
use axle_hir_core::naming::Visibility;

use axle_hir_exports::{HirFunctionExport, StdlibModule};

use axle_project::layout;

use super::type_ref::format_type_ref;
use super::{class_data, fn_data, ranked, type_data, CompletionRank};
use crate::session::document::Document;
use crate::session::imports::module_use_path;
use crate::session::stdlib::stdlib;

/// Import completion entry: stdlib paths first, then the project's local
/// modules when the active document has a filesystem path.
pub(super) fn import_items(doc: &Document, segments: &[String]) -> Vec<CompletionItem> {
    let mut out = stdlib_import_items(segments);
    if let Some(path) = &doc.path {
        append_local_module_items(&mut out, segments, path);
    }
    out
}

/// Stdlib branch of import completion. The stdlib metadata keys modules
/// by `/`-separated paths (`"std/collections/hashmap"`); the source
/// surface uses `::`. We propose the importable symbols reachable under
/// the typed prefix (so `use std::collections::|` offers `HashMap` even
/// though it lives in the `hashmap` submodule) and the next path segment
/// of each descendant module (so the user can keep drilling).
fn stdlib_import_items(segments: &[String]) -> Vec<CompletionItem> {
    // Depth at which a prefix names a real namespace (`std::collections`)
    // rather than the bare `std` root: below it, only module segments are
    // proposed so the whole library doesn't flood the bare `use std::|`.
    const SYMBOL_PREFIX_DEPTH: usize = 2;
    let prefix = segments.join("/");
    let want_symbols = segments.len() >= SYMBOL_PREFIX_DEPTH;
    let mut out = Vec::new();
    let mut seen_seg = HashSet::new();
    let mut seen_sym = HashSet::new();

    for module in &stdlib().modules {
        let under_prefix = prefix.is_empty()
            || module.path == prefix
            || module.path.starts_with(&format!("{prefix}/"));
        if !under_prefix {
            continue;
        }

        if want_symbols {
            append_import_symbols(&mut out, module, &mut seen_sym);
        }

        // Next path segment of this descendant module → drill-down.
        let parent = if prefix.is_empty() {
            String::new()
        } else {
            format!("{prefix}/")
        };
        if module.path.starts_with(&parent) && module.path.len() > parent.len() {
            let next = module.path[parent.len()..].split('/').next().unwrap_or("");
            if !next.is_empty() && seen_seg.insert(next.to_string()) {
                out.push(ranked(
                    CompletionItem {
                        label: next.to_string(),
                        kind: Some(CompletionItemKind::MODULE),
                        detail: Some(format!("module {}{}", module_use_path(&parent), next)),
                        ..Default::default()
                    },
                    CompletionRank::User,
                ));
            }
        }
    }
    out
}

/// Append a module's importable surface (free fns, classes, types,
/// traits), deduped by `(kind, name)`, with signature detail + docs.
fn append_import_symbols(
    out: &mut Vec<CompletionItem>,
    module: &StdlibModule,
    seen: &mut HashSet<(u8, String)>,
) {
    let path = module_use_path(&module.path);
    for f in &module.hir.functions {
        if f.name.contains(naming::LLVM_SEP) || naming::is_internal(&f.name) {
            continue;
        }
        // A `use a::b::|` import path may only name the public surface; a
        // non-public free function is unimportable, so it is never offered.
        if f.visibility != Visibility::Public {
            continue;
        }
        if seen.insert((0, f.name.clone())) {
            out.push(ranked(
                CompletionItem {
                    label: f.name.clone(),
                    kind: Some(CompletionItemKind::FUNCTION),
                    detail: Some(describe_export_signature(f)),
                    // Doc ships lazily via `completionItem/resolve`.
                    data: Some(fn_data(&module.path, &f.name)),
                    ..Default::default()
                },
                CompletionRank::Stdlib,
            ));
        }
    }
    for c in &module.hir.classes {
        if seen.insert((1, c.name.clone())) {
            out.push(ranked(
                CompletionItem {
                    label: c.name.clone(),
                    kind: Some(CompletionItemKind::CLASS),
                    detail: Some(format!("class · {path}")),
                    data: Some(class_data(&module.path, &c.name)),
                    ..Default::default()
                },
                CompletionRank::Stdlib,
            ));
        }
    }
    for i in &module.hir.traits {
        if seen.insert((2, i.name.clone())) {
            out.push(ranked(
                CompletionItem {
                    label: i.name.clone(),
                    kind: Some(CompletionItemKind::INTERFACE),
                    detail: Some(format!("trait · {path}")),
                    ..Default::default()
                },
                CompletionRank::Stdlib,
            ));
        }
    }
    for t in &module.hir.types {
        if seen.insert((3, t.name.clone())) {
            out.push(ranked(
                CompletionItem {
                    label: t.name.clone(),
                    kind: Some(CompletionItemKind::STRUCT),
                    detail: Some(format!("type · {path}")),
                    data: Some(type_data(&module.path, &t.name)),
                    ..Default::default()
                },
                CompletionRank::Stdlib,
            ));
        }
    }
}

/// Local-module branch: for `use crate::…::|` (or a bare relative path)
/// propose the project's module files and folders under the typed prefix,
/// so the new file structure is navigable from a `use` line. Resolution
/// mirrors the compiler's: `crate::` from the package root, anything else
/// relative to the active file's folder.
fn append_local_module_items(out: &mut Vec<CompletionItem>, segments: &[String], active: &Path) {
    if segments
        .first()
        .map(|s| s == layout::SEG_STD)
        .unwrap_or(false)
    {
        return; // the stdlib branch owns `std::…`
    }
    let model = axle_project::model::discover(active);
    let file_dir = active.parent().unwrap_or(&model.root);
    let segs: Vec<&str> = segments.iter().map(String::as_str).collect();

    let base_dir = if segs.is_empty() {
        // `use |` — offer the crate root plus the active file's siblings.
        out.push(local_module_item(layout::SEG_CRATE, "module root"));
        file_dir.to_path_buf()
    } else {
        match axle_project::module_dir_for(file_dir, &model.root, &segs) {
            Some(d) => d,
            None => return,
        }
    };
    list_local_modules(out, &base_dir, active);
}

/// Push a MODULE completion for each subfolder and `.axle` file directly
/// under `dir`, skipping the active file itself. Deduped by label.
fn list_local_modules(out: &mut Vec<CompletionItem>, dir: &Path, active: &Path) {
    let entries = match fs::read_dir(dir) {
        Ok(e) => e,
        Err(_) => return,
    };
    let mut seen: HashSet<String> = HashSet::new();
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
                if seen.insert(name.to_string()) {
                    out.push(local_module_item(name, "module folder"));
                }
            }
        } else if p
            .extension()
            .map(|x| x == layout::AXLE_EXT)
            .unwrap_or(false)
            && p != active
        {
            if let Some(stem) = p.file_stem().and_then(|n| n.to_str()) {
                if seen.insert(stem.to_string()) {
                    out.push(local_module_item(stem, "module"));
                }
            }
        }
    }
}

/// A local-module MODULE completion item, ranked above the stdlib so a
/// project's own modules surface first.
fn local_module_item(name: &str, detail: &str) -> CompletionItem {
    ranked(
        CompletionItem {
            label: name.to_string(),
            kind: Some(CompletionItemKind::MODULE),
            detail: Some(detail.to_string()),
            ..Default::default()
        },
        CompletionRank::User,
    )
}

/// Render a stdlib free function's signature for a completion detail.
pub(super) fn describe_export_signature(f: &HirFunctionExport) -> String {
    let params: Vec<_> = f.params.iter().map(format_type_ref).collect();
    format!(
        "fn {}({}) : {}",
        f.name,
        params.join(", "),
        format_type_ref(&f.return_type),
    )
}
