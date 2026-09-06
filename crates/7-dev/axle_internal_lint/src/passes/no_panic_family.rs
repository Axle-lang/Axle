//! CONV-022 / CONV-023 — no panic-family macro, and no hollow `.expect("")`.
//!
//! A panic macro is a crash with no user-facing diagnostic, and its unwind can
//! cross the FFI boundary. The impossible case is a propagated typed error, or
//! an `.expect("<invariant>")` whose message *is* the invariant — which is why
//! an empty message is a violation and not a shorter one.
//!
//! # The allowlist the syntax tree deletes
//!
//! One shape the rule's rationale does not reach: a panic inside a `const` or
//! `static` initialiser. The compiler evaluates it, so it is a build failure
//! and never a crash, and modelling it as a typed error would move a build
//! failure to runtime — the wrong direction.
//!
//! The text scanner could not see that shape, because "is this expression
//! evaluated at compile time" is not a property of a line. It needed a
//! hand-kept allowlist of `path|substring` entries, a staleness check so an
//! entry that stopped matching failed the run, and a fixture for each. All of
//! it existed to encode one structural fact.
//!
//! Here the fact is the structure: the walk knows whether it is inside a
//! `const` item's initialiser, because it entered through one. No allowlist,
//! nothing to keep true, and no way for a second panic added beside a
//! justified one to inherit its exemption — the question is asked of each
//! macro, not of the file that holds it.
//!
//! `assert!` and `debug_assert!` are not in the family: CONV-023 admits a
//! debug-only invariant harness, and in a `const` they are the same build
//! failure by another spelling.

use syn::visit::Visit;

use super::{line_of, Pass};
use crate::corpus::Corpus;
use crate::report::{Finding, Report, Rule};

/// The macros that crash a running program with no diagnostic.
const FAMILY: [&str; 4] = ["panic", "unreachable", "todo", "unimplemented"];

pub struct NoPanicFamily;

impl Pass for NoPanicFamily {
    fn rule(&self) -> Rule {
        Rule::NoPanicFamily
    }

    fn run(&self, corpus: &Corpus, report: &mut Report) {
        for file in corpus.production() {
            let mut v = Walk {
                in_const: 0,
                out: Vec::new(),
            };
            v.visit_file(&file.ast);
            for (line, found, remedy) in v.out {
                report.push(Finding {
                    rule: Rule::NoPanicFamily,
                    file: file.path.clone(),
                    line,
                    found,
                    remedy,
                });
            }
        }
    }
}

struct Walk {
    /// Depth of `const` / `static` initialisers currently entered. A counter
    /// rather than a flag: a `const` whose initialiser contains a block with
    /// another `const` is still compile-time all the way down.
    in_const: usize,
    out: Vec<(usize, String, String)>,
}

impl Walk {
    fn note_macro(&mut self, mac: &syn::Macro) {
        if self.in_const > 0 {
            return;
        }
        let Some(name) = mac.path.get_ident().map(|i| i.to_string()) else {
            return;
        };
        if !FAMILY.contains(&name.as_str()) {
            return;
        }
        self.out.push((
            line_of(mac.path.segments[0].ident.span()),
            format!("{name}!"),
            "propagate a typed error (`internal_err(msg::…)` / `SemanticError::*`), \
             or state the invariant in `.expect(\"…\")` when it is genuinely unreachable"
                .to_string(),
        ));
    }
}

impl<'ast> Visit<'ast> for Walk {
    fn visit_item(&mut self, item: &'ast syn::Item) {
        if super::item_is_test_gated(item) {
            return;
        }
        // A `const` / `static` initialiser is evaluated by the compiler, so a
        // panic in it is a build failure. Entering through the item is what
        // makes that structural instead of a list of blessed lines.
        let is_const = matches!(item, syn::Item::Const(_) | syn::Item::Static(_));
        if is_const {
            self.in_const += 1;
        }
        syn::visit::visit_item(self, item);
        if is_const {
            self.in_const -= 1;
        }
    }

    fn visit_impl_item(&mut self, item: &'ast syn::ImplItem) {
        if super::impl_item_is_test_gated(item) {
            return;
        }
        let is_const = matches!(item, syn::ImplItem::Const(_));
        if is_const {
            self.in_const += 1;
        }
        syn::visit::visit_impl_item(self, item);
        if is_const {
            self.in_const -= 1;
        }
    }

    fn visit_expr_const(&mut self, c: &'ast syn::ExprConst) {
        self.in_const += 1;
        syn::visit::visit_expr_const(self, c);
        self.in_const -= 1;
    }

    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        self.note_macro(mac);
        syn::visit::visit_macro(self, mac);
    }

    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        // `.expect("")` documents nothing, which is no better than `.unwrap()`.
        // Asked of the argument's *value*, so the raw and escaped spellings of
        // an empty string are one case rather than two patterns.
        if call.method == "expect" && call.args.len() == 1 {
            if let syn::Expr::Lit(lit) = &call.args[0] {
                if let syn::Lit::Str(s) = &lit.lit {
                    if s.value().trim().is_empty() {
                        self.out.push((
                            line_of(call.method.span()),
                            ".expect(\"\")".to_string(),
                            "the message IS the justification — state what makes the \
                             `None` unreachable"
                                .to_string(),
                        ));
                    }
                }
            }
        }
        syn::visit::visit_expr_method_call(self, call);
    }
}
