//! Scoped-path completion (`Namespace::|`).
//!
//! A `::` path names a *type-level* scope, so the only members it can reach
//! are an enum's variants or a class's **static** methods — never instance
//! members (those need a value, reached through `.` in [`super::members`]).
//! Kept apart from member completion so the two receiver kinds — a value
//! (`.`) versus a type-level scope (`::`) — stay one responsibility each.

use tower_lsp::lsp_types::{CompletionItem, CompletionItemKind};

use axle_hir::naming;
use axle_hir::stdlib_metadata::{HirFunctionExport, HirModuleExport, Visibility};
use axle_hir::HirTypeDef;

use crate::completion::members::bare_method_name;
use crate::completion::{apply_call_snippet, names_analysis, smethod_data};
use crate::document::Document;
use crate::render;
use crate::stdlib::stdlib;

/// `Namespace::|` completion. A `::` path names a *type-level* scope, so
/// the only members it can reach are an enum's variants or a class's
/// **static** methods — never instance methods or fields (those need a
/// value, reached through `.`).
pub(super) fn scoped_items(
    doc: &Document,
    namespace_text: &str,
    snippets: bool,
) -> Vec<CompletionItem> {
    let mut out = Vec::new();
    // Look types up by name only (no offsets), so the last good analysis is
    // enough: `Class::|` static completion survives a mid-edit parse error.
    if let Some(analysis) = names_analysis(doc) {
        let hir = &analysis.hir;
        for (_, def) in &hir.types {
            match def {
                // `Enum::|` → the enum's variants.
                HirTypeDef::Enum { name, variants, .. } if name == namespace_text => {
                    out.extend(variants.iter().map(|v| CompletionItem {
                        label: v.name.clone(),
                        kind: Some(CompletionItemKind::ENUM_MEMBER),
                        ..Default::default()
                    }));
                    return out;
                }
                // `Class::|` / `Exc::|` → its `static fn` methods only.
                HirTypeDef::Class { name, methods, .. }
                | HirTypeDef::Exception { name, methods, .. }
                    if name == namespace_text =>
                {
                    for &fid in methods {
                        let Some(f) = hir.functions.get(fid.0 as usize) else {
                            continue;
                        };
                        if !f.kind.is_static_method() || naming::is_synthetic_function(&f.name) {
                            continue;
                        }
                        let bare = bare_method_name(&f.name);
                        let item = CompletionItem {
                            label: bare.to_string(),
                            kind: Some(CompletionItemKind::METHOD),
                            detail: Some(render::function_signature(hir, f)),
                            ..Default::default()
                        };
                        out.push(apply_call_snippet(
                            item,
                            snippets,
                            bare,
                            &render::param_names(hir, f),
                        ));
                    }
                    return out;
                }
                _ => {}
            }
        }
    }
    // Fallback: stdlib namespace exports (e.g. `Console::|` / `Math::|`).
    // A class method is exposed only when its `HirFunctionExport.is_static`
    // is set and it is `Public` — `::` proposes the exposed statics
    // exclusively, matching the user-class path above.
    for module in &stdlib().modules {
        for cls in &module.hir.classes {
            if cls.name != namespace_text {
                continue;
            }
            for m in &cls.methods {
                if naming::is_synthetic_function(m) {
                    continue;
                }
                let Some(export) = stdlib_static_export(&module.hir, &cls.name, m) else {
                    continue;
                };
                if !export.is_static || export.visibility != Visibility::Public {
                    continue;
                }
                let bare = bare_method_name(m);
                let item = CompletionItem {
                    label: bare.to_string(),
                    kind: Some(CompletionItemKind::METHOD),
                    // Doc ships lazily via `completionItem/resolve`; the raw
                    // method name keys its index-aligned `method_docs` entry.
                    data: Some(smethod_data(&module.path, &cls.name, m)),
                    ..Default::default()
                };
                out.push(apply_call_snippet(
                    item,
                    snippets,
                    bare,
                    &export_placeholders(export),
                ));
            }
            return out;
        }
    }
    out
}

/// The function export backing a stdlib class method `Class.method`, or
/// `None` when it isn't in the module's function table. The short name
/// lives in `HirClassExport.methods`; the full signature (with the
/// `is_static` flag and `visibility`) lives under the qualified
/// `Class.method` name. Shared with signature help, which renders a stdlib
/// static's popup straight from this export.
pub(crate) fn stdlib_static_export<'a>(
    hir: &'a HirModuleExport,
    class: &str,
    method: &str,
) -> Option<&'a HirFunctionExport> {
    let qualified = naming::llvm_name(class, method);
    hir.functions.iter().find(|f| f.name == qualified)
}

/// Snippet placeholders for a stdlib static method. Prefers the real source
/// parameter names when the export carries a full set, falling back to
/// positional `p1, p2, …` of the same arity — either way the snippet's tab
/// stops match the call's true argument count.
fn export_placeholders(f: &HirFunctionExport) -> Vec<String> {
    if f.param_names.len() == f.params.len() && !f.param_names.is_empty() {
        return f.param_names.clone();
    }
    (0..f.params.len()).map(|i| format!("p{}", i + 1)).collect()
}
