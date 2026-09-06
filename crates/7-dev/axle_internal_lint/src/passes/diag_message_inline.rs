//! CONV-008 / CONV-009 — a user-facing message is written in its factory.
//!
//! Every message lives in a typed factory — `axle_codegen::error::msg::*` on
//! one side, `SemanticError::*` on the other — so that changing a wording is
//! one edit rather than a hunt through every site that duplicated it. And a
//! type is rendered by `pretty_type`, never by `{:?}`, which prints the
//! internal representation where the reader expects the source form.
//!
//! # The four-line lookback becomes the nesting
//!
//! The text form could not ask whether a `format!` *is* an argument of a
//! diagnostic construction, so it approximated: find a `format!` that spills
//! across lines or holds prose, then look up to four lines back for
//! `internal_err(`, `unsupported(`, `.message(` or `Err(`. Four is a guess in
//! both directions — a longer construction escapes it, and an unrelated
//! `format!` four lines under an `Err(` is reported.
//!
//! Here the relationship that window was approximating is the tree: the
//! `format!` sits inside the diagnostic call's arguments, at any depth and
//! whatever the line breaks. The awk that kept a rolling four-line buffer, and
//! the region file it read to know where production stopped, have nothing left
//! to do.

use syn::visit::Visit;

use super::scope::{Scope, SEMA_AND_CODEGEN};
use super::{impl_item_is_test_gated, item_is_test_gated, line_of, Pass};
use crate::corpus::{Corpus, SourceFile};
use crate::report::{Finding, Report, Rule};

const SCOPE: Scope = SEMA_AND_CODEGEN;

/// The message factories: the one place a wording is supposed to be written.
const FACTORIES: &[&str] = &["/error/msg/", "/error/mod.rs"];

/// The constructions that carry a message to the user.
const DIAG_CALLS: [&str; 3] = ["internal_err", "unsupported", "Err"];
/// The same, spelled as a method on a builder.
const DIAG_METHODS: [&str; 1] = ["message"];

/// Fields whose `{:?}` rendering is an internal representation.
const TYPE_FIELDS: [&str; 4] = ["ty", "return_type", "expected", "found"];

pub struct DiagMessageInline;

impl Pass for DiagMessageInline {
    fn rule(&self) -> Rule {
        Rule::DiagMessageInline
    }

    fn run(&self, corpus: &Corpus, report: &mut Report) {
        for file in corpus.production() {
            if !SCOPE.covers(file) || is_factory(file) {
                continue;
            }
            let mut w = Walk { out: Vec::new() };
            w.visit_file(&file.ast);
            for (line, found, remedy) in w.out {
                report.push(Finding {
                    rule: Rule::DiagMessageInline,
                    file: file.path.clone(),
                    line,
                    found,
                    remedy,
                });
            }
        }
    }
}

fn is_factory(file: &SourceFile) -> bool {
    let p = format!("/{}", file.path.to_string_lossy().replace('\\', "/"));
    FACTORIES.iter().any(|f| p.contains(f))
}

struct Walk {
    out: Vec<(usize, String, String)>,
}

/// The format string of a `format!` invocation, if its first token is one.
fn format_literal(mac: &syn::Macro) -> Option<syn::LitStr> {
    let first = mac.tokens.clone().into_iter().next()?;
    let proc_macro2::TokenTree::Literal(l) = first else {
        return None;
    };
    syn::parse_str::<syn::LitStr>(&l.to_string()).ok()
}

/// `true` when the format string reads as a sentence rather than as a label.
///
/// A space is what separates the two. Kept from the text form because it is
/// the right question, not because it was already there: a factory exists for
/// wording, and a label like `"heap.ptr"` is not wording.
fn is_prose(s: &str) -> bool {
    s.trim().contains(' ')
}

/// Every `format!` reachable from an expression, with its line.
fn formats_within(expr: &syn::Expr) -> Vec<(usize, syn::Macro)> {
    struct F {
        out: Vec<(usize, syn::Macro)>,
    }
    impl<'ast> Visit<'ast> for F {
        fn visit_macro(&mut self, mac: &'ast syn::Macro) {
            if mac.path.is_ident("format") {
                self.out
                    .push((line_of(mac.path.segments[0].ident.span()), mac.clone()));
            }
            syn::visit::visit_macro(self, mac);
        }
    }
    let mut f = F { out: Vec::new() };
    f.visit_expr(expr);
    f.out
}

/// `true` when the invocation reads a field whose `{:?}` is an internal
/// representation.
fn mentions_a_type_field(mac: &syn::Macro) -> bool {
    let toks: Vec<proc_macro2::TokenTree> = mac.tokens.clone().into_iter().collect();
    toks.windows(2).any(|w| {
        matches!(&w[0], proc_macro2::TokenTree::Punct(p) if p.as_char() == '.')
            && matches!(&w[1], proc_macro2::TokenTree::Ident(i)
                if TYPE_FIELDS.contains(&i.to_string().as_str()))
    })
}

impl Walk {
    /// A `format!` reached from a diagnostic construction is a message written
    /// at the site.
    fn note_diag_args<'a>(&mut self, args: impl Iterator<Item = &'a syn::Expr>) {
        for arg in args {
            for (line, mac) in formats_within(arg) {
                let Some(lit) = format_literal(&mac) else {
                    continue;
                };
                if is_prose(&lit.value()) {
                    self.out.push((
                        line,
                        format!("format!({:?}, …) at a diagnostic site", lit.value()),
                        "move the wording to a factory in `error/msg/*` (or to a \
                         `SemanticError::*` constructor) and call it here"
                            .to_string(),
                    ));
                }
            }
        }
    }
}

impl<'ast> Visit<'ast> for Walk {
    fn visit_item(&mut self, item: &'ast syn::Item) {
        if item_is_test_gated(item) {
            return;
        }
        syn::visit::visit_item(self, item);
    }

    fn visit_impl_item(&mut self, item: &'ast syn::ImplItem) {
        if impl_item_is_test_gated(item) {
            return;
        }
        syn::visit::visit_impl_item(self, item);
    }

    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        if let syn::Expr::Path(p) = &*call.func {
            if p.path
                .segments
                .last()
                .is_some_and(|s| DIAG_CALLS.contains(&s.ident.to_string().as_str()))
            {
                self.note_diag_args(call.args.iter());
            }
        }
        syn::visit::visit_expr_call(self, call);
    }

    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        if DIAG_METHODS.contains(&call.method.to_string().as_str()) {
            self.note_diag_args(call.args.iter());
        }
        syn::visit::visit_expr_method_call(self, call);
    }

    /// CONV-009: `{:?}` over a type field, wherever it is formatted. The
    /// rendering is wrong for the reader whether or not a diagnostic call
    /// happens to sit within four lines of it.
    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        if mac.path.is_ident("format") {
            if let Some(lit) = format_literal(mac) {
                if lit.value().contains("{:?}") && mentions_a_type_field(mac) {
                    self.out.push((
                        line_of(mac.path.segments[0].ident.span()),
                        "format!(\"{:?}\", … a type field …)".to_string(),
                        "render the type with `axle_sema::pretty::pretty_type` — `{:?}` \
                         prints the internal representation, not the source form"
                            .to_string(),
                    ));
                }
            }
        }
        syn::visit::visit_macro(self, mac);
    }
}
