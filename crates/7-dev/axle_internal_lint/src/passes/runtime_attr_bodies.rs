//! What the runtime's own functions do, read from their syntax trees.
//!
//! The answers [`super::runtime_attr_claim`] decides on: for a symbol, the set
//! of bodies its function reaches — its own, then the functions of the runtime
//! it calls, transitively — and, per body, the names it may hold values in, the
//! names it mentions, and the names it calls as plain functions.
//!
//! # Two readings this module names rather than hides
//!
//! A **name shared by two functions** of the runtime (an exported `drain` and a
//! private one) makes the walk follow both: the reachable set grows, and a rule
//! that refuses on it can only gain a finding, never lose one. The alternative —
//! following whichever the map kept — would decide by insertion order.
//!
//! A call reached through a **method** (`x.poll()`, the shape a `Drop` impl
//! takes) is not recorded: the receiver's type is what says whether the callee
//! is a function value, and a syntax tree does not carry types. Following every
//! `x.y(…)` would flag every method call in the crate.
//!
//! The caller's question — *is this call going through a value?* — is answered
//! by [`Body::bare_calls`], and three shapes are deliberately not a value the
//! body was handed: a closure parameter (`impl FnOnce(…)` is the body
//! monomorphised over code the runtime supplies), a closure literal bound by
//! `let` (the body's own code), and a callee written through a path rather
//! than a bare name (a path addresses an item).
//!
//! Entry: the corpus. Exit: answers only — [`Index::build`] writes nothing.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use syn::visit::{self, Visit};
use syn::{Block, Expr, Item, Pat, Signature};

use super::is_test_gated;
use crate::corpus::Corpus;

/// The crate the bodies come from. A row for a symbol defined outside it — a
/// libc entry, a stdlib native — has no body here to read.
const RUNTIME: &str = "crates/4-runtime/axle_runtime/";

/// What one body says.
#[derive(Default)]
pub(super) struct Body {
    /// The names that may hold a value: every parameter, and every name a
    /// pattern binds — `let`, a `for` element, a closure's argument.
    pub(super) values: BTreeSet<String>,
    /// Every name the body reaches through a path, however qualified.
    pub(super) mentions: BTreeSet<String>,
    /// Every name the body calls, by the last segment of the callee's path —
    /// what the transitive walk follows.
    pub(super) calls: BTreeSet<String>,
    /// The subset called through a **bare** name — a single segment, never a
    /// path. Only a bare callee can be a value the body holds:
    /// a qualified path addresses an item, so it is never the local binding a
    /// call through a value goes to.
    pub(super) bare_calls: BTreeSet<String>,
}

/// The runtime's bodies, and every `static` the runtime declares.
pub(super) struct Index {
    /// By name, because a row names a symbol, and the symbol *is* the
    /// function's identifier under `#[no_mangle]`.
    bodies: BTreeMap<String, Vec<Body>>,
    statics: BTreeSet<String>,
}

impl Index {
    /// Read the runtime's bodies and statics.
    ///
    /// A helper the entry reaches is an ordinary function of the same crate,
    /// collected for the transitive walk; a static is only ever read out of the
    /// runtime's own bodies, so the ones a codegen or sema file declares are
    /// not candidates for a name a runtime body happens to spell the same.
    pub(super) fn build(corpus: &Corpus) -> Self {
        let mut bodies: BTreeMap<String, Vec<Body>> = BTreeMap::new();
        let mut statics = BTreeSet::new();
        for file in &corpus.files {
            if !file
                .path
                .to_string_lossy()
                .replace('\\', "/")
                .starts_with(RUNTIME)
            {
                continue;
            }
            let mut walk = Decls {
                bodies: &mut bodies,
                statics: &mut statics,
            };
            walk.visit_file(&file.ast);
        }
        Self { bodies, statics }
    }

    /// Every body the symbol's function reaches — its own first, then the
    /// functions it calls, transitively. Empty when no function of the runtime
    /// defines the symbol.
    pub(super) fn reachable(&self, symbol: &str) -> Vec<&Body> {
        let Some(_) = self.bodies.get(symbol) else {
            return Vec::new();
        };
        let mut seen: BTreeSet<&str> = BTreeSet::new();
        let mut queue: VecDeque<&str> = VecDeque::new();
        let mut out = Vec::new();
        queue.push_back(symbol);
        while let Some(name) = queue.pop_front() {
            if !seen.insert(name) {
                continue;
            }
            let Some(bodies) = self.bodies.get(name) else {
                continue;
            };
            for body in bodies {
                out.push(body);
                for called in &body.calls {
                    if self.bodies.contains_key(called) && !seen.contains(called.as_str()) {
                        queue.push_back(called);
                    }
                }
            }
        }
        out
    }

    /// Whether `name` is a `static` the runtime declares.
    pub(super) fn is_static(&self, name: &str) -> bool {
        self.statics.contains(name)
    }
}

/// Collects the runtime's bodies and the statics it declares.
struct Decls<'a> {
    bodies: &'a mut BTreeMap<String, Vec<Body>>,
    statics: &'a mut BTreeSet<String>,
}

impl<'ast> Visit<'ast> for Decls<'_> {
    fn visit_item(&mut self, item: &'ast Item) {
        if let Some(attrs) = item_attrs(item) {
            if is_test_gated(attrs) {
                return;
            }
        }
        match item {
            Item::Static(s) => {
                self.statics.insert(s.ident.to_string());
            }
            Item::Fn(f) => {
                self.bodies
                    .entry(f.sig.ident.to_string())
                    .or_default()
                    .push(read_body(&f.sig, &f.block));
            }
            _ => {}
        }
        visit::visit_item(self, item);
    }
}

/// The attributes an item carries, for the test gate.
fn item_attrs(item: &Item) -> Option<&[syn::Attribute]> {
    match item {
        Item::Fn(f) => Some(&f.attrs),
        Item::Static(s) => Some(&s.attrs),
        Item::Const(c) => Some(&c.attrs),
        Item::Impl(i) => Some(&i.attrs),
        Item::Struct(s) => Some(&s.attrs),
        Item::Enum(e) => Some(&e.attrs),
        Item::Mod(m) => Some(&m.attrs),
        Item::Use(u) => Some(&u.attrs),
        _ => None,
    }
}

/// What one body says: the names it may hold values in, the names it mentions,
/// and the names it calls as functions.
fn read_body(sig: &Signature, block: &Block) -> Body {
    let mut reader = Reader::default();
    for arg in &sig.inputs {
        if let syn::FnArg::Typed(t) = arg {
            if is_function_pointer(&t.ty) {
                reader.bind(&t.pat);
            }
        }
    }
    reader.visit_block(block);
    reader.into_body()
}

/// Whether a parameter's type is a **plain function pointer**.
///
/// Only then is the value a code address chosen by whoever called in — the
/// shape a registered destructor has. A closure parameter (`impl FnOnce(…)`, a
/// generic) is the body monomorphised over code the runtime supplies itself,
/// and calling it runs nothing a row could be wrong about.
fn is_function_pointer(ty: &syn::Type) -> bool {
    matches!(ty, syn::Type::FnPtr(_))
}

#[derive(Default)]
struct Reader {
    values: BTreeSet<String>,
    mentions: BTreeSet<String>,
    calls: BTreeSet<String>,
    bare_calls: BTreeSet<String>,
}

impl Reader {
    fn into_body(self) -> Body {
        Body {
            values: self.values,
            mentions: self.mentions,
            calls: self.calls,
            bare_calls: self.bare_calls,
        }
    }

    /// Record every name a pattern binds, at any depth.
    fn bind(&mut self, pat: &Pat) {
        let mut binder = Binder::default();
        binder.visit_pat(pat);
        self.values.extend(binder.0);
    }
}

impl<'ast> Visit<'ast> for Reader {
    /// A `let` binding is a value the body may call through, unless it is a
    /// **closure literal defined here**: that one is this body's own code, so
    /// calling it runs nothing a row could be wrong about.
    fn visit_local(&mut self, local: &'ast syn::Local) {
        let defines_a_closure = local
            .init
            .as_ref()
            .is_some_and(|i| matches!(&*i.expr, syn::Expr::Closure(_)));
        if !defines_a_closure {
            self.bind(&local.pat);
        }
        visit::visit_local(self, local);
    }

    fn visit_expr_for_loop(&mut self, l: &'ast syn::ExprForLoop) {
        self.bind(&l.pat);
        visit::visit_expr_for_loop(self, l);
    }

    /// A closure's parameters are **not** bound as the enclosing body's
    /// values: the body never handed them in, and a call to one is the closure
    /// applied to arguments of its own. A closure a body hands out and calls is
    /// still caught, through the call to the binding that holds it.
    fn visit_expr_closure(&mut self, c: &'ast syn::ExprClosure) {
        visit::visit_expr_closure(self, c);
    }

    fn visit_arm(&mut self, arm: &'ast syn::Arm) {
        self.bind(&arm.pat);
        visit::visit_arm(self, arm);
    }

    fn visit_expr_path(&mut self, path: &'ast syn::ExprPath) {
        if let Some(last) = path.path.segments.last() {
            self.mentions.insert(last.ident.to_string());
        }
        visit::visit_expr_path(self, path);
    }

    /// The last segment of the callee's path, however the path is qualified —
    /// a bare name, a `self`-qualified one and a full module path all name the
    /// same function. Whether the call goes through a *value* is the caller's
    /// question: it intersects these names with the body's bindings.
    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        if let Expr::Path(p) = &*call.func {
            if let Some(last) = p.path.segments.last() {
                let name = last.ident.to_string();
                if p.path.segments.len() == 1 {
                    self.bare_calls.insert(name.clone());
                }
                self.calls.insert(name);
            }
        }
        visit::visit_expr_call(self, call);
    }
}

#[derive(Default)]
struct Binder(BTreeSet<String>);

impl<'ast> Visit<'ast> for Binder {
    fn visit_pat_ident(&mut self, pat: &'ast syn::PatIdent) {
        self.0.insert(pat.ident.to_string());
        visit::visit_pat_ident(self, pat);
    }
}
