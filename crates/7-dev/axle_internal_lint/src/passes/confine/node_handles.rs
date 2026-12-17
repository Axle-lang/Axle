//! The anchor of the two node shapes: which identifiers hold a HIR node, and,
//! for the write shape, which hold a payload stamp's own place.
//!
//! A field is the subject of [`Shape::HirNodeFieldRead`] /
//! [`Shape::HirNodeFieldWrite`] only when the value it belongs to came from a
//! HIR accessor or a node-typed parameter, so the walk tracks the identifiers
//! currently bound to one. The write shape tracks two more bindings, both
//! introduced by a pattern: the payload an `HirExprKind::Index(i)` binds, a
//! handle like any node, and the field an `HirLValue::Index { check, .. }`
//! binds, a place whose `*check = …` is the write.
//!
//! Entry: one function body at a time ([`NodeHandles::enter`] clears the
//! bindings). Exit: the answers `is_node` and `holds_place` give for that body.
//!
//! [`Shape::HirNodeFieldRead`]: super::table::Shape::HirNodeFieldRead
//! [`Shape::HirNodeFieldWrite`]: super::table::Shape::HirNodeFieldWrite

use std::collections::BTreeSet;

use syn::visit::Visit;

use super::function_table::PatIdents;
use crate::passes::hir_fields::{PayloadPatterns, FACT_GROUP_STRUCTS, NODE_STRUCTS};

/// The accessors that hand out a HIR node, or the fact group a node carries
/// (`HirArithBinary::div_mut` hands out `DivFacts`): a field read or written is
/// the rule's subject when the value it belongs to came from one of these.
const NODE_ACCESSORS: [&str; 4] = ["current_local", "current_param", "current_fn", "div_mut"];

/// The identifiers bound to a node, and to a payload stamp's place.
#[derive(Default)]
pub(super) struct NodeHandles {
    /// Bound to a node or a payload: through a node-typed parameter, a `let`,
    /// a `let … else`, a `for` head, a closure applied to a node, or a
    /// payload pattern.
    handles: BTreeSet<String>,
    /// Bound by a struct pattern to a stamped field of a payload enum variant.
    places: BTreeSet<String>,
}

impl NodeHandles {
    /// Start a body: an identifier bound in one body must not read as one in
    /// the next. The body's own HIR-node parameters are bound here, which is
    /// the only place they enter.
    pub(super) fn enter(&mut self, sig: &syn::Signature) {
        self.handles.clear();
        self.places.clear();
        for input in &sig.inputs {
            let syn::FnArg::Typed(typed) = input else {
                continue;
            };
            if is_hir_node_type(&typed.ty) {
                self.bind(&typed.pat);
            }
        }
    }

    /// Every identifier `pat` introduces holds a node.
    pub(super) fn bind(&mut self, pat: &syn::Pat) {
        let mut idents = PatIdents { out: Vec::new() };
        idents.visit_pat(pat);
        self.handles.extend(idents.out);
    }

    /// `true` when `expr` evaluates to a HIR node: a call to one of
    /// [`NODE_ACCESSORS`], any of the wrappers that preserve the value (`?`,
    /// `&`, a paren or group), or an identifier already bound to one.
    pub(super) fn is_node(&self, expr: &syn::Expr) -> bool {
        match expr {
            syn::Expr::MethodCall(call) => {
                NODE_ACCESSORS.contains(&call.method.to_string().as_str())
                    || self.is_node(&call.receiver)
            }
            syn::Expr::Call(call) => match &*call.func {
                syn::Expr::Path(p) => p
                    .path
                    .segments
                    .last()
                    .is_some_and(|s| NODE_ACCESSORS.contains(&s.ident.to_string().as_str())),
                _ => false,
            },
            syn::Expr::Try(t) => self.is_node(&t.expr),
            syn::Expr::Reference(r) => self.is_node(&r.expr),
            syn::Expr::Paren(p) => self.is_node(&p.expr),
            syn::Expr::Group(g) => self.is_node(&g.expr),
            syn::Expr::Path(p) => p
                .path
                .get_ident()
                .is_some_and(|i| self.handles.contains(&i.to_string())),
            _ => false,
        }
    }

    /// Bind every identifier a closure's parameters name, when the closure is
    /// an argument to a call applied to a node — `local.map(|l| …)`, where
    /// `local` already holds one. Any other argument shape binds nothing.
    pub(super) fn bind_closure_params(&mut self, arg: &syn::Expr) {
        let syn::Expr::Closure(closure) = arg else {
            return;
        };
        for input in &closure.inputs {
            self.bind(input);
        }
    }

    /// `HirExprKind::Index(i)` — the payload a carrier variant holds is bound
    /// like a node, so `i.check = …` is the field write the rule reports.
    pub(super) fn bind_payload(&mut self, pat: &syn::PatTupleStruct, payloads: &PayloadPatterns) {
        if names_variant(&pat.path, &payloads.carriers) {
            for elem in &pat.elems {
                self.bind(elem);
            }
        }
    }

    /// `HirLValue::Index { check, .. }` / `{ check: c, .. }` — each stamped
    /// field the pattern names binds its place.
    pub(super) fn bind_places(
        &mut self,
        pat: &syn::PatStruct,
        payloads: &PayloadPatterns,
        subject: &BTreeSet<String>,
    ) {
        if !names_variant(&pat.path, &payloads.places) {
            return;
        }
        for field in &pat.fields {
            let syn::Member::Named(name) = &field.member else {
                continue;
            };
            if !subject.contains(&name.to_string()) {
                continue;
            }
            let mut idents = PatIdents { out: Vec::new() };
            idents.visit_pat(&field.pat);
            self.places.extend(idents.out);
        }
    }

    /// The place a `*target = …` writes, when `target` is a bound stamp place.
    pub(super) fn holds_place(&self, target: &syn::Expr) -> Option<String> {
        let syn::Expr::Unary(unary) = target else {
            return None;
        };
        if !matches!(unary.op, syn::UnOp::Deref(_)) {
            return None;
        }
        let syn::Expr::Path(p) = &*unary.expr else {
            return None;
        };
        let name = p.path.get_ident()?.to_string();
        self.places.contains(&name).then_some(name)
    }
}

/// A parameter typed as one of [`NODE_STRUCTS`] holds a node for the whole
/// body, so a field read off it is the same finding. Without this the rule is
/// bounded by *how the node arrived* — a lowerer taking `f: &HirFunction` would
/// read every stamp off it with nothing red, which is the leak a rule naming
/// the node rather than its provenance has to close.
///
/// A [`FACT_GROUP_STRUCTS`] type counts too, for the write shape that confines
/// its fields. The read shape's subject is derived from [`NODE_STRUCTS`] alone,
/// so a group's field never becomes a read finding through this.
fn is_hir_node_type(ty: &syn::Type) -> bool {
    match ty {
        syn::Type::Reference(r) => is_hir_node_type(&r.elem),
        syn::Type::Paren(p) => is_hir_node_type(&p.elem),
        syn::Type::Group(g) => is_hir_node_type(&g.elem),
        syn::Type::Path(p) => p.path.segments.last().is_some_and(|s| {
            let name = s.ident.to_string();
            NODE_STRUCTS.contains(&name.as_str()) || FACT_GROUP_STRUCTS.contains(&name.as_str())
        }),
        _ => false,
    }
}

/// Whether `path` names one of `variants`: `Enum::Variant` by its last two
/// segments, a bare `Variant` (a glob-imported enum) by its name alone.
///
/// The bare form cannot tell which enum a glob import came from, so a namesake
/// variant of an unrelated enum binds a handle too: the rule over-reports, never
/// misses a write.
fn names_variant(path: &syn::Path, variants: &BTreeSet<(String, String)>) -> bool {
    let segments: Vec<String> = path.segments.iter().map(|s| s.ident.to_string()).collect();
    match segments.as_slice() {
        [] => false,
        [variant] => variants.iter().any(|(_, v)| v == variant),
        [.., owner, variant] => variants.contains(&(owner.clone(), variant.clone())),
    }
}
