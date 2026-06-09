//! Member completion (`receiver.|`) and scoped-path completion
//! (`Namespace::|`).

use super::format_user_function_sig;
use crate::document::Document;
use crate::stdlib::stdlib;
use axle_hir::{naming, HirExpr, HirProgram, HirType, HirTypeDef, HirVisit, TypeId};
use tower_lsp::lsp_types::{CompletionItem, CompletionItemKind};

pub(super) fn member_items(doc: &Document, receiver_end: u32) -> Vec<CompletionItem> {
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
        // Numeric / bool receivers route `.toString()` to the matching
        // `…ToString` free fn in sema (see `try_numeric_method`); mirror
        // exactly that surface here.
        HirType::I32 | HirType::I64 | HirType::F64 | HirType::Bool => {
            collect_numeric_methods(&mut out)
        }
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
                    detail: Some(crate::render::render_type(hir, &f.ty)),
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
                    detail: Some(crate::render::render_type(hir, &f.ty)),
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
                            .map(|p| crate::render::render_type(hir, &p.ty))
                            .collect::<Vec<_>>()
                            .join(", "),
                        crate::render::render_type(hir, &m.return_type)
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

/// The primitive numeric / bool method surface — only `toString()`
/// today, matching `try_numeric_method` in sema.
fn collect_numeric_methods(out: &mut Vec<CompletionItem>) {
    out.push(CompletionItem {
        label: "toString".into(),
        kind: Some(CompletionItemKind::METHOD),
        detail: Some("() : string".into()),
        ..Default::default()
    });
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

pub(super) fn scoped_items(doc: &Document, namespace_text: &str) -> Vec<CompletionItem> {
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

/// Find the smallest HirExpr whose span ends exactly at `target_end` and
/// belongs to `source`. Resolves the "receiver" expression in
/// `receiver.|`.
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
