//! Every IR op in codegen goes through the kernel's guarded `FnBuilder`, never
//! inkwell's `Builder` directly.
//!
//! `cg.ir()` wraps each op with the check the raw call has no room for: a
//! terminator refuses a block already closed, a φ refuses an empty incoming
//! list and type-checks the ones it takes, `alloca_in_entry` places the slot
//! where the entry block wants it, and the arithmetic wrappers are generic over
//! inkwell's math traits so one door serves scalar and SIMD. Reaching
//! `cg.mcg.builder` steps past all of them, and what it produces still verifies
//! for the shapes the author had in mind.
//!
//! # The one exception
//!
//! inkwell marks `build_in_bounds_gep` and `build_gep` `unsafe`, and the
//! in-bounds proof belongs to the caller — no wrapper can discharge it — so the
//! general-pointer GEP is written at the site behind a `// SAFETY:` note. The
//! safe field GEP lives on `cg.ir()` as `struct_gep`.
//!
//! # Why a lint pass and not a grep gate
//!
//! This is the rule that paid for the distinction. Its shell predecessor
//! matched `cg.mcg.builder.build_*` on one line and reported OK over
//! sixty-eight violations, because rustfmt splits a long chain:
//!
//! ```text
//! cg.mcg
//!     .builder
//!     .build_extract_value(…)
//! ```
//!
//! The rewrite that followed carried a two-state machine over lines to
//! reconstruct the chain — a spelling-dependent parser, in awk, for a question
//! the syntax tree answers by construction. A field access is the same access
//! whatever the formatter does to it.

use syn::visit::Visit;

use super::{impl_item_is_test_gated, item_is_test_gated, line_of, Pass};
use crate::corpus::Corpus;
use crate::report::{Finding, Report, Rule};

/// The crate this rule is about. The kernel owns the raw builder; its callers
/// do not.
const CRATE: &str = "axle_codegen";

/// The field chain that reaches inkwell's builder: `<anything>.mcg.builder`.
const CARRIER: &str = "mcg";
const BUILDER: &str = "builder";

/// The two ops inkwell marks `unsafe`, which the kernel therefore cannot wrap.
const UNSAFE_GEP: &[&str] = &["build_in_bounds_gep", "build_gep"];

/// The one file that hands the raw builder onward rather than emitting with it:
/// `ProgramCodegen::ir` constructs the guarded `FnBuilder` from it, which is
/// what every other site is told to use. The shell gate this replaces permitted
/// the site by accident — its pattern spelled the `cg.` prefix, and this one
/// reads `self.mcg.builder`.
const WHITELIST: &[&str] = &["crates/3-codegen/axle_codegen/src/hir_codegen/ctx/llvm_helpers.rs"];

pub struct RawBuilderInCodegen;

impl Pass for RawBuilderInCodegen {
    fn rule(&self) -> Rule {
        Rule::RawBuilderInCodegen
    }

    fn run(&self, corpus: &Corpus, report: &mut Report) {
        for file in corpus.production() {
            if file.crate_name() != Some(CRATE) {
                continue;
            }
            let rel = file.path.to_string_lossy().replace('\\', "/");
            if WHITELIST.contains(&rel.as_str()) {
                continue;
            }
            let mut walk = Walk { out: Vec::new() };
            walk.visit_file(&file.ast);
            for (line, wrote) in walk.out {
                report.push(Finding {
                    rule: Rule::RawBuilderInCodegen,
                    file: file.path.clone(),
                    line,
                    found: wrote,
                    remedy: "route the op through `cg.ir()` — terminators, φ via \
                             `phi_seal`, arithmetic, casts, vector ops, store / load / \
                             call / memcpy / memset / `alloca_in_entry` / `struct_gep`. \
                             The only raw use is the unsafe general-pointer GEP"
                        .to_string(),
                });
            }
        }
    }
}

/// The span of `builder` when `expr` is a field access ending in
/// `.mcg.builder`, so a finding points at the field and not at the head of the
/// chain — which is a different line once rustfmt has split it.
fn builder_field(expr: &syn::Expr) -> Option<proc_macro2::Span> {
    let syn::Expr::Field(outer) = expr else {
        return None;
    };
    let syn::Member::Named(name) = &outer.member else {
        return None;
    };
    if name != BUILDER {
        return None;
    }
    let syn::Expr::Field(inner) = &*outer.base else {
        return None;
    };
    matches!(&inner.member, syn::Member::Named(c) if c == CARRIER).then(|| name.span())
}

struct Walk {
    out: Vec<(usize, String)>,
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

    fn visit_expr(&mut self, expr: &'ast syn::Expr) {
        // A method call on the builder is judged as a whole, so the receiver is
        // not visited a second time and reported again as a bare access.
        if let syn::Expr::MethodCall(call) = expr {
            if builder_field(&call.receiver).is_some() {
                let method = call.method.to_string();
                if !UNSAFE_GEP.contains(&method.as_str()) {
                    self.out
                        .push((line_of(call.method.span()), format!(".{method}(…)")));
                }
                for arg in &call.args {
                    self.visit_expr(arg);
                }
                return;
            }
        }
        // Anything else that names the field hands the raw builder to someone:
        // a `&cg.mcg.builder` binding, or an argument passed to a helper.
        if let Some(span) = builder_field(expr) {
            self.out
                .push((line_of(span), format!("{CARRIER}.{BUILDER}")));
            return;
        }
        syn::visit::visit_expr(self, expr);
    }
}
