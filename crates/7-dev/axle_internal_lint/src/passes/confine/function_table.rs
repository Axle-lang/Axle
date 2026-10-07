//! The anchor of [`Shape::FunctionNameAsIdentity`]: which identifiers hold a
//! function the program's function table handed out.
//!
//! The rule is about a read *from the table*, not about the word `name` — an AST
//! node's, a class's and an annotation's name are compared the same way and there
//! the name is the subject. So the walk tracks the identifiers bound to a table
//! entry (a `let`, a `for`, a closure applied to the table) and flags a `==` /
//! `!=` on the `name` of one of them.
//!
//! [`Shape::FunctionNameAsIdentity`]: super::table::Shape::FunctionNameAsIdentity

use std::collections::BTreeSet;

use syn::visit::{self, Visit};

use crate::passes::line_of;

/// The accessors whose iteration hands out the program's functions.
const FUNCTION_TABLE_ACCESSORS: [&str; 3] = [
    "iter_user_functions",
    "iter_source_functions",
    "iter_rewritable_functions",
];

/// `true` when `expr` reads the program's function table, however the chain is
/// spelled: `program.functions`, `hir.functions.iter()`,
/// `program.iter_user_functions()`, through the wrappers that preserve a value.
fn reads_function_table(expr: &syn::Expr) -> bool {
    match expr {
        syn::Expr::Field(f) => matches!(&f.member, syn::Member::Named(id) if id == "functions"),
        syn::Expr::MethodCall(m) => {
            FUNCTION_TABLE_ACCESSORS.contains(&m.method.to_string().as_str())
                || reads_function_table(&m.receiver)
        }
        syn::Expr::Call(c) => reads_function_table(&c.func),
        syn::Expr::Paren(p) => reads_function_table(&p.expr),
        syn::Expr::Group(g) => reads_function_table(&g.expr),
        syn::Expr::Reference(r) => reads_function_table(&r.expr),
        _ => false,
    }
}

/// Every identifier a pattern binds.
pub(super) struct PatIdents {
    pub(super) out: Vec<String>,
}

impl<'ast> Visit<'ast> for PatIdents {
    fn visit_pat_ident(&mut self, pat: &'ast syn::PatIdent) {
        self.out.push(pat.ident.to_string());
        visit::visit_pat_ident(self, pat);
    }
}

/// The identifiers currently bound to a function of the table.
#[derive(Default)]
pub(super) struct FunctionTableBindings {
    bound: BTreeSet<String>,
}

impl FunctionTableBindings {
    fn bind_pattern(&mut self, pat: &syn::Pat) {
        let mut idents = PatIdents { out: Vec::new() };
        idents.visit_pat(pat);
        self.bound.extend(idents.out);
    }

    /// `let f = …functions…;` — every identifier the binding introduces.
    pub(super) fn bind_local(&mut self, local: &syn::Local) {
        if local
            .init
            .as_ref()
            .is_some_and(|init| reads_function_table(&init.expr))
        {
            self.bind_pattern(&local.pat);
        }
    }

    /// `for f in …functions…` — a range is not the table.
    pub(super) fn bind_for(&mut self, f: &syn::ExprForLoop) {
        if !matches!(&*f.expr, syn::Expr::Range(_)) && reads_function_table(&f.expr) {
            self.bind_pattern(&f.pat);
        }
    }

    /// A closure applied to the table takes functions, so its parameters name
    /// functions.
    pub(super) fn bind_closures_applied(&mut self, call: &syn::ExprMethodCall) {
        if !reads_function_table(&call.receiver) {
            return;
        }
        for arg in &call.args {
            if let syn::Expr::Closure(closure) = arg {
                for input in &closure.inputs {
                    self.bind_pattern(input);
                }
            }
        }
    }

    /// The lines of `f.name == …` / `… != f.name` in `b` where `f` came from the
    /// table. A paren-wrapped base (`(f).name`) is not recognised, which is the
    /// safe direction — the rule refuses to guess.
    pub(super) fn name_comparisons(&self, b: &syn::ExprBinary) -> Vec<usize> {
        if !matches!(b.op, syn::BinOp::Eq(_) | syn::BinOp::Ne(_)) {
            return Vec::new();
        }
        [&b.left, &b.right]
            .into_iter()
            .filter_map(|side| {
                let syn::Expr::Field(f) = &**side else {
                    return None;
                };
                let syn::Member::Named(name) = &f.member else {
                    return None;
                };
                let syn::Expr::Path(p) = &*f.base else {
                    return None;
                };
                let base = p.path.get_ident()?.to_string();
                (name == "name" && self.bound.contains(&base)).then(|| line_of(name.span()))
            })
            .collect()
    }
}
