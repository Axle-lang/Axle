//! The scan behind a row: every site in one file matching a [`Shape`].
//!
//! The two node shapes — [`Shape::HirNodeFieldRead`] and its write counterpart
//! — are the ones with a derived subject, and the ones carrying state across
//! the walk: a field is the rule's subject only when the value it belongs to
//! came from a HIR accessor, so the walk tracks the identifiers currently bound
//! to one.
//!
//! Test code is skipped structurally — `#[cfg(test)]` guards an item, so what
//! it guards is never visited — and that is deliberate for this family: a
//! fixture that spells the shape itself and compares it against what the door
//! produces is a *check* on the door, not a second answer.

use std::collections::BTreeSet;

use syn::visit::{self, Visit};

use super::function_table::{FunctionTableBindings, PatIdents};
use super::table::Shape;
use crate::passes::hir_fields::NODE_STRUCTS;
use crate::passes::{impl_item_is_test_gated, item_is_test_gated, line_of};

/// The accessors that hand out a HIR node. One half of the anchor of
/// [`Shape::HirNodeFieldRead`]: the field read is the rule's subject when the
/// value it reads came from one of these.
const NODE_ACCESSORS: [&str; 3] = ["current_local", "current_param", "current_fn"];

/// The other half: a parameter typed as one of [`NODE_STRUCTS`] holds a node for
/// the whole body, so a field read off it is the same finding. Without this the
/// rule is bounded by *how the node arrived* — a lowerer taking
/// `f: &HirFunction` would read every stamp off it with nothing red, which is
/// the leak a rule naming the node rather than its provenance has to close.
fn is_hir_node_type(ty: &syn::Type) -> bool {
    match ty {
        syn::Type::Reference(r) => is_hir_node_type(&r.elem),
        syn::Type::Paren(p) => is_hir_node_type(&p.elem),
        syn::Type::Group(g) => is_hir_node_type(&g.elem),
        syn::Type::Path(p) => p
            .path
            .segments
            .last()
            .is_some_and(|s| NODE_STRUCTS.contains(&s.ident.to_string().as_str())),
        _ => false,
    }
}

/// Every site in `file` matching `shape`, as `(line, what was written)`.
pub(super) fn found_in(
    shape: &Shape,
    file: &crate::corpus::SourceFile,
    subject: Option<&BTreeSet<String>>,
) -> Vec<(usize, String)> {
    let mut walk = Walk {
        shape,
        subject,
        handles: BTreeSet::new(),
        fn_table: FunctionTableBindings::default(),
        out: Vec::new(),
    };
    walk.visit_file(&file.ast);
    walk.out
}

struct Walk<'a> {
    shape: &'a Shape,
    /// The fields the HIR node structs declare, when the corpus holds them.
    subject: Option<&'a BTreeSet<String>>,
    /// Identifiers currently bound to a value a [`NODE_ACCESSORS`] call handed
    /// out — through `let`, a `let … else`, or a closure parameter applied to
    /// such a value. A subject field read off one of these is the finding.
    handles: BTreeSet<String>,
    /// The identifiers bound to a function of the program's function table, for
    /// [`Shape::FunctionNameAsIdentity`].
    fn_table: FunctionTableBindings,
    out: Vec<(usize, String)>,
}

impl Walk<'_> {
    /// `true` when this shape's subject is a field of a node this walk tracks —
    /// the two directions of the same anchor. Both bind the handles below, so
    /// the read rule and the write rule agree on what "a node" is.
    fn anchors_nodes(&self) -> bool {
        matches!(
            self.shape,
            Shape::HirNodeFieldRead | Shape::HirNodeFieldWrite
        )
    }

    /// `true` when `expr` evaluates to a HIR node: a call to one of
    /// [`NODE_ACCESSORS`], any of the wrappers that preserve the value (`?`,
    /// `&`, a paren or group), or an identifier already bound to one.
    fn is_hir_node_expr(&self, expr: &syn::Expr) -> bool {
        match expr {
            syn::Expr::MethodCall(call) => {
                NODE_ACCESSORS.contains(&call.method.to_string().as_str())
                    || self.is_hir_node_expr(&call.receiver)
            }
            syn::Expr::Call(call) => match &*call.func {
                syn::Expr::Path(p) => p
                    .path
                    .segments
                    .last()
                    .is_some_and(|s| NODE_ACCESSORS.contains(&s.ident.to_string().as_str())),
                _ => false,
            },
            syn::Expr::Try(t) => self.is_hir_node_expr(&t.expr),
            syn::Expr::Reference(r) => self.is_hir_node_expr(&r.expr),
            syn::Expr::Paren(p) => self.is_hir_node_expr(&p.expr),
            syn::Expr::Group(g) => self.is_hir_node_expr(&g.expr),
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
    fn bind_closure_params(&mut self, arg: &syn::Expr) {
        let syn::Expr::Closure(closure) = arg else {
            return;
        };
        for input in &closure.inputs {
            let mut idents = PatIdents { out: Vec::new() };
            idents.visit_pat(input);
            self.handles.extend(idents.out);
        }
    }
}

impl Walk<'_> {
    /// Whether `path`'s last segments are `want`, and the rendered name if so.
    fn path_matches(path: &syn::Path, want: &[&str]) -> Option<String> {
        let segs: Vec<String> = path.segments.iter().map(|s| s.ident.to_string()).collect();
        if segs.len() < want.len() {
            return None;
        }
        let tail = &segs[segs.len() - want.len()..];
        (tail.iter().zip(want).all(|(a, b)| a == b)).then(|| want.join("::"))
    }

    fn note_path(&mut self, path: &syn::Path) {
        match self.shape {
            Shape::PathSuffix(want) => {
                if let Some(found) = Self::path_matches(path, want) {
                    let line = path.segments.last().map_or(0, |s| line_of(s.ident.span()));
                    self.out.push((line, found));
                }
            }
            Shape::Ident(name) => {
                for seg in &path.segments {
                    if seg.ident == name {
                        self.out
                            .push((line_of(seg.ident.span()), (*name).to_string()));
                    }
                }
            }
            Shape::IdentPrefix(prefix) => {
                for seg in &path.segments {
                    let name = seg.ident.to_string();
                    if name.starts_with(prefix) {
                        self.out.push((line_of(seg.ident.span()), name));
                    }
                }
            }
            Shape::MethodCall(_)
            | Shape::FieldRead(_)
            | Shape::HirNodeFieldRead
            | Shape::HirNodeFieldWrite
            | Shape::DistinctMatchArms(_)
            | Shape::CallArgLiteral { .. }
            | Shape::FunctionNameAsIdentity => {}
        }
    }
}

impl<'ast> Visit<'ast> for Walk<'_> {
    fn visit_item(&mut self, item: &'ast syn::Item) {
        if item_is_test_gated(item) {
            return;
        }
        visit::visit_item(self, item);
    }

    fn visit_impl_item(&mut self, item: &'ast syn::ImplItem) {
        if impl_item_is_test_gated(item) {
            return;
        }
        visit::visit_impl_item(self, item);
    }

    /// A handle lives inside one function body: an identifier bound to a node
    /// in one body must not read as one in the next. The body's own HIR-node
    /// parameters are bound here, which is the only place they enter.
    fn visit_signature(&mut self, sig: &'ast syn::Signature) {
        if self.anchors_nodes() {
            self.handles.clear();
            for input in &sig.inputs {
                let syn::FnArg::Typed(typed) = input else {
                    continue;
                };
                if !is_hir_node_type(&typed.ty) {
                    continue;
                }
                let mut idents = PatIdents { out: Vec::new() };
                idents.visit_pat(&typed.pat);
                self.handles.extend(idents.out);
            }
        }
        visit::visit_signature(self, sig);
    }

    /// `let local = cg.current_local(id);` / `let Some(f) = cg.current_fn()
    /// else { … };` — every identifier the binding introduces holds a node.
    fn visit_local(&mut self, local: &'ast syn::Local) {
        if matches!(self.shape, Shape::FunctionNameAsIdentity) {
            self.fn_table.bind_local(local);
        }
        if self.anchors_nodes() {
            if let Some(init) = &local.init {
                if self.is_hir_node_expr(&init.expr) {
                    let mut idents = PatIdents { out: Vec::new() };
                    idents.visit_pat(&local.pat);
                    self.handles.extend(idents.out);
                }
            }
        }
        visit::visit_local(self, local);
    }

    fn visit_expr_assign(&mut self, assign: &'ast syn::ExprAssign) {
        if matches!(self.shape, Shape::FieldRead(_)) {
            // The target is written, not read. Its own receiver still is —
            // `a.b.c = x` reads `a.b` — so the descent skips only the outermost
            // field of the left-hand side.
            if let syn::Expr::Field(f) = &*assign.left {
                self.visit_expr(&f.base);
            } else {
                self.visit_expr(&assign.left);
            }
            self.visit_expr(&assign.right);
            return;
        }
        // The write counterpart: the target is a stamp on a node this walk is
        // tracking. Reading that same field is how every consumer works and is
        // no finding; assigning it is the second writer the rule is about.
        if matches!(self.shape, Shape::HirNodeFieldWrite) {
            if let (Some(subject), syn::Expr::Field(f)) = (self.subject, &*assign.left) {
                if let syn::Member::Named(id) = &f.member {
                    if subject.contains(&id.to_string()) && self.is_hir_node_expr(&f.base) {
                        self.out.push((line_of(id.span()), format!(".{id} = …")));
                    }
                }
            }
        }
        visit::visit_expr_assign(self, assign);
    }

    /// A `for` head binds one element per iteration, and the write rule needs
    /// it: the shape that concludes most facts here is the pass stamping inside
    /// the loop that fills the table — `for f in program.functions.iter_mut()`.
    /// Without this the write rule would be bounded by how the node arrived,
    /// and that loop would assign bare with nothing red. A range binds an
    /// integer instead and is the one head whose value is not an element.
    ///
    /// The read rule keeps its provenance anchor, and the difference is
    /// deliberate. A write names the node it stamps; a read is matched on the
    /// *name* of the field, so binding every container element would read a
    /// field named like a node's off any value whatsoever — `for a in args`
    /// over `HirExpr`s, then `a.ty`, `a.kind`, which the node structs share.
    /// The provenance anchor is what keeps the read subject a node rather than
    /// a word.
    fn visit_expr_for_loop(&mut self, f: &'ast syn::ExprForLoop) {
        if matches!(self.shape, Shape::FunctionNameAsIdentity) {
            self.fn_table.bind_for(f);
        }
        if matches!(self.shape, Shape::HirNodeFieldWrite)
            && !matches!(&*f.expr, syn::Expr::Range(_))
        {
            let mut idents = PatIdents { out: Vec::new() };
            idents.visit_pat(&f.pat);
            self.handles.extend(idents.out);
        }
        visit::visit_expr_for_loop(self, f);
    }

    /// The finding: `f.name == …` / `… != f.name` where `f` came from the
    /// program's function table.
    fn visit_expr_binary(&mut self, b: &'ast syn::ExprBinary) {
        if matches!(self.shape, Shape::FunctionNameAsIdentity) {
            for line in self.fn_table.name_comparisons(b) {
                self.out.push((line, ".name compared".to_string()));
            }
        }
        visit::visit_expr_binary(self, b);
    }

    fn visit_expr_field(&mut self, field: &'ast syn::ExprField) {
        match self.shape {
            Shape::FieldRead(names) => {
                if let syn::Member::Named(id) = &field.member {
                    if let Some(name) = names.iter().find(|n| id == *n) {
                        self.out.push((line_of(id.span()), format!(".{name}")));
                    }
                }
            }
            Shape::HirNodeFieldRead => {
                if let (Some(subject), syn::Member::Named(id)) = (self.subject, &field.member) {
                    if subject.contains(&id.to_string()) && self.is_hir_node_expr(&field.base) {
                        self.out.push((line_of(id.span()), format!(".{id}")));
                    }
                }
            }
            _ => {}
        }
        visit::visit_expr_field(self, field);
    }

    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        if let Shape::CallArgLiteral { path, any_of } = self.shape {
            if let syn::Expr::Path(p) = &*call.func {
                if Self::path_matches(&p.path, path).is_some() {
                    let mut lits = LitStrings { out: Vec::new() };
                    for arg in &call.args {
                        lits.visit_expr(arg);
                    }
                    for (line, text) in lits.out {
                        if let Some(hit) = any_of.iter().find(|n| text.contains(**n)) {
                            self.out
                                .push((line, format!("{}(\"…{hit}…\")", path.join("::"))));
                        }
                    }
                }
            }
        }
        visit::visit_expr_call(self, call);
    }

    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        if let Shape::MethodCall(names) = self.shape {
            if let Some(name) = names.iter().find(|n| call.method == **n) {
                self.out
                    .push((line_of(call.method.span()), format!(".{name}(…)")));
            }
        }
        // A closure applied to a node takes the node as its argument: its
        // parameter is one more handle. Bound before the descent so the body
        // below sees it.
        if self.anchors_nodes() && self.is_hir_node_expr(&call.receiver) {
            for arg in &call.args {
                self.bind_closure_params(arg);
            }
        }
        if matches!(self.shape, Shape::FunctionNameAsIdentity) {
            self.fn_table.bind_closures_applied(call);
        }
        visit::visit_expr_method_call(self, call);
    }

    fn visit_path(&mut self, path: &'ast syn::Path) {
        self.note_path(path);
        visit::visit_path(self, path);
    }

    fn visit_expr_match(&mut self, m: &'ast syn::ExprMatch) {
        if let Shape::DistinctMatchArms(sets) = self.shape {
            let mut covered: BTreeSet<usize> = BTreeSet::new();
            for arm in &m.arms {
                // One arm, one rung. An or-pattern naming several is the
                // projection, and it covers none of them for this purpose.
                if matches!(arm.pat, syn::Pat::Or(_)) {
                    continue;
                }
                let mut named: Vec<usize> = Vec::new();
                let mut w = PatPaths { out: Vec::new() };
                w.visit_pat(&arm.pat);
                for path in &w.out {
                    for (i, want) in sets.iter().enumerate() {
                        if Self::path_matches(path, want).is_some() {
                            named.push(i);
                        }
                    }
                }
                if let [one] = named[..] {
                    covered.insert(one);
                }
            }
            if covered.len() == sets.len() {
                let line = m
                    .arms
                    .first()
                    .map_or(0, |a| line_of(syn::spanned::Spanned::span(&a.pat)));
                self.out.push((
                    line,
                    format!("a `match` resolving all {} rungs", sets.len()),
                ));
            }
        }
        visit::visit_expr_match(self, m);
    }
}

/// Every path named inside one pattern.
struct PatPaths {
    out: Vec<syn::Path>,
}

impl<'ast> Visit<'ast> for PatPaths {
    fn visit_path(&mut self, path: &'ast syn::Path) {
        self.out.push(path.clone());
        visit::visit_path(self, path);
    }
}

/// Every string literal inside one expression, with its line.
struct LitStrings {
    out: Vec<(usize, String)>,
}

impl<'ast> Visit<'ast> for LitStrings {
    fn visit_lit_str(&mut self, lit: &'ast syn::LitStr) {
        self.out.push((line_of(lit.span()), lit.value()));
    }
}
