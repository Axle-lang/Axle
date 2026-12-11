//! Member completion (`receiver.|`) and scoped-path completion
//! (`Namespace::|`).

use tower_lsp::lsp_types::{CompletionItem, CompletionItemKind};

use axle_common::limits;
use axle_hir_core::ids::TypeId;
use axle_hir_core::naming;
use axle_hir_core::tables::primitive_methods;
use axle_hir_core::ty::HirType;

use axle_hir::expr::HirExpr;
use axle_hir::program::{HirProgram, HirTypeDef};
use axle_hir::visitor::HirVisit;

use super::context;
use super::enclosing::ExtentTrust;
use super::receiver::ReceiverSite;
use crate::hover::render;
use crate::session::document::Document;

/// `snippets` is the client's `completionItem.snippetSupport` capability;
/// when set, each method item carries a `name(${1:p})$0` call snippet.
pub(super) fn member_items(
    doc: &Document,
    receiver_end: u32,
    snippets: bool,
) -> Vec<CompletionItem> {
    // Primary path: the current analysis whose byte offsets match the rope
    // lets us resolve the exact receiver expression by its span end.
    if let Some((analysis, source)) = doc.current_analysis_with_source() {
        let mut finder = ExprByEndFinder {
            target_end: receiver_end,
            source,
            found: None,
        };
        axle_hir::visitor::walk_hir_program(&mut finder, &analysis.hir);
        if let Some(recv) = finder.found {
            return items_for_type(&recv.ty, &analysis.hir, snippets);
        }
    }
    // Fallback: `receiver.` with no member after the dot is not an expression
    // the parser keeps, so no node ends at the dot. The receiver's *declared*
    // type is still known from the analysis, so resolve a bare identifier by
    // name and keep proposing its members while the user types.
    member_items_by_name(doc, receiver_end, snippets)
}

/// Name-based receiver resolution. Reads the identifier immediately before
/// the `.` straight from the rope, then looks its declared type up in the
/// scope of the function around the cursor. A non-identifier receiver (a
/// call, an index) yields nothing.
fn member_items_by_name(doc: &Document, receiver_end: u32, snippets: bool) -> Vec<CompletionItem> {
    let Some(slice) = doc.rope.get_byte_slice(..receiver_end as usize) else {
        return Vec::new();
    };
    let name = context::trailing_identifier(&slice.to_string());
    if name.is_empty() {
        return Vec::new();
    }
    let analyses = doc.name_analyses();
    let Some(&(analysis, origin)) = analyses.first() else {
        return Vec::new();
    };
    let site = ReceiverSite {
        source: doc.report.as_ref().map(|report| report.source_id),
        offset: receiver_end,
        extents: ExtentTrust::of(doc, origin),
    };
    let Some(ty) = site.declared_type_of(&analysis.hir, &name) else {
        return Vec::new();
    };
    items_for_type(&ty, &analysis.hir, snippets)
}

fn items_for_type(ty: &HirType, hir: &HirProgram, snippets: bool) -> Vec<CompletionItem> {
    let mut out = Vec::new();
    match ty {
        HirType::User(id) => collect_user_type_members(*id, hir, &mut out, 0, snippets),
        HirType::String => collect_primitive_methods(
            primitive_methods::STRING_METHODS
                .iter()
                .map(|e| (e.name, &e.ret)),
            hir,
            &mut out,
            snippets,
        ),
        // A numeric receiver offers the shared table's rows for it, filtered by
        // exact receiver equality — the same rows sema dispatches against, so
        // completion never falls behind. The guard reads the table the filter
        // walks, so an empty completion cannot read as "no such method".
        ty if primitive_methods::NUMERIC_METHODS
            .iter()
            .any(|e| &e.receiver == ty) =>
        {
            collect_primitive_methods(
                primitive_methods::NUMERIC_METHODS
                    .iter()
                    .filter(|e| &e.receiver == ty)
                    .map(|e| (e.name, &e.ret)),
                hir,
                &mut out,
                snippets,
            )
        }
        HirType::HeapOwned(inner) | HirType::HeapShared(inner) | HirType::Borrow(inner) => {
            return items_for_type(inner, hir, snippets)
        }
        HirType::Nullable(inner) => return items_for_type(inner, hir, snippets),
        _ => {}
    }
    // Built-in properties (`arr.length`, `string.length`) — the same
    // `builtin_properties` SSOT sema resolves against, so completion never
    // drifts from what actually type-checks. No-op for a type with none.
    collect_builtin_properties(ty, hir, &mut out);
    out
}

/// Push a FIELD-kind completion per built-in property applicable to `ty`
/// (`arr.length`, `string.length`, `string.byteLength`) — a property read, so
/// no call snippet.
/// Enumerated from `axle_hir_core::tables::builtin_properties`, the SSOT sema resolves
/// member access against.
fn collect_builtin_properties(ty: &HirType, hir: &HirProgram, out: &mut Vec<CompletionItem>) {
    use axle_hir_core::tables::builtin_properties::{
        builtin_properties_for, builtin_property, PropertyLowering,
    };
    for name in builtin_properties_for(ty) {
        let ret = match builtin_property(name, ty) {
            Some(PropertyLowering::ArrayLen) => HirType::I64,
            Some(PropertyLowering::StdlibCall { ret, .. }) => ret,
            Some(PropertyLowering::Builtin { ret, .. }) => ret,
            Some(PropertyLowering::CodePoint) => HirType::U32,
            None => continue,
        };
        out.push(CompletionItem {
            label: name.into(),
            kind: Some(CompletionItemKind::FIELD),
            detail: Some(format!(": {}", render::render_type(hir, &ret))),
            ..Default::default()
        });
    }
}

fn collect_user_type_members(
    id: TypeId,
    hir: &HirProgram,
    out: &mut Vec<CompletionItem>,
    depth: u32,
    snippets: bool,
) {
    // Inheritance walk cap — guards against malformed cycles. Shares the
    // compiler's own inheritance limit so completion never cuts off a
    // hierarchy the compiler would still accept.
    if depth as usize > limits::MAX_INHERITANCE_DEPTH {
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
            traits,
            ..
        }
        | HirTypeDef::Exception {
            fields,
            methods,
            base,
            traits,
            ..
        } => {
            for f in fields {
                out.push(CompletionItem {
                    label: f.name.clone(),
                    kind: Some(CompletionItemKind::FIELD),
                    detail: Some(render::render_type(hir, &f.ty)),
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
                // A stdlib class's synthetic ctor/factory carries its raw FFI
                // symbol as its name (`__axle_stdlib_net_Socket_new`); it isn't
                // a user-callable instance method, so any `__`-prefixed internal
                // symbol is hidden rather than leaked as a completion label.
                // Read the *member*: a native method's key is qualified
                // (`Socket.__release`), so the prefix is not at the start of the
                // name.
                if naming::is_internal(f.member_name()) {
                    continue;
                }
                // `instance.` shows instance members only — a `static fn`
                // is reached through `Class::`, never off a value.
                if f.kind.is_static_method() {
                    continue;
                }
                let bare = f.member_name();
                let item = CompletionItem {
                    label: bare.to_string(),
                    kind: Some(CompletionItemKind::METHOD),
                    detail: Some(render::function_signature(hir, f)),
                    ..Default::default()
                };
                let item = super::with_return_type(item, &render::render_type(hir, &f.return_type));
                out.push(super::apply_call_snippet(
                    item,
                    snippets,
                    bare,
                    &render::param_names(hir, f),
                ));
            }
            if let Some(base_id) = base {
                collect_user_type_members(*base_id, hir, out, depth + 1, snippets);
            }
            for iface in traits {
                collect_user_type_members(*iface, hir, out, depth + 1, snippets);
            }
        }
        HirTypeDef::Struct { fields, .. } => {
            for f in fields {
                out.push(CompletionItem {
                    label: f.name.clone(),
                    kind: Some(CompletionItemKind::FIELD),
                    detail: Some(render::render_type(hir, &f.ty)),
                    ..Default::default()
                });
            }
        }
        HirTypeDef::Trait {
            methods, extends, ..
        } => {
            for m in methods {
                // An trait method exposes parameter *types*, not names —
                // use the rendered types as snippet placeholders.
                let placeholders: Vec<String> = m
                    .params
                    .iter()
                    .map(|p| render::render_type(hir, &p.ty))
                    .collect();
                let item = CompletionItem {
                    label: m.name.clone(),
                    kind: Some(CompletionItemKind::METHOD),
                    detail: Some(format!(
                        "({}) : {}",
                        placeholders.join(", "),
                        render::render_type(hir, &m.return_type)
                    )),
                    ..Default::default()
                };
                let item = super::with_return_type(item, &render::render_type(hir, &m.return_type));
                out.push(super::apply_call_snippet(
                    item,
                    snippets,
                    &m.name,
                    &placeholders,
                ));
            }
            for ext in extends {
                collect_user_type_members(*ext, hir, out, depth + 1, snippets);
            }
        }
        HirTypeDef::Enum { .. } | HirTypeDef::Alias { .. } => {}
    }
}

/// Push a completion item per primitive method, rendering each return type
/// through the shared [`crate::hover::render`] surface. The method list comes from
/// `axle_hir_core::tables::primitive_methods` — the same SSOT sema dispatches against —
/// so the proposal set can never drift from what actually resolves.
/// Parameters are omitted here (they would be a hand-mirror); signature help
/// fills them in when the user types `(`.
fn collect_primitive_methods<'a>(
    methods: impl Iterator<Item = (&'a str, &'a HirType)>,
    hir: &HirProgram,
    out: &mut Vec<CompletionItem>,
    snippets: bool,
) {
    for (name, ret) in methods {
        let item = CompletionItem {
            label: name.into(),
            kind: Some(CompletionItemKind::METHOD),
            detail: Some(format!(": {}", render::render_type(hir, ret))),
            ..Default::default()
        };
        // The primitive-method table carries no parameter info, so the
        // snippet is a zero-placeholder `name()$0` call.
        out.push(super::apply_call_snippet(item, snippets, name, &[]));
    }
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
        axle_hir::visitor::walk_hir_expr(self, expr);
    }
}
