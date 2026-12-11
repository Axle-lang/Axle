//! A function the compiler invents is opened by [`SynthFn`], not by hand.
//!
//! A spawn thunk, a function-value adapter, a join-resume state machine: each
//! is built in the middle of a caller's body and finished before that body
//! resumes, and each had its own copy of the same four steps — add the
//! function `Internal`, append an entry block, remember where the caller was,
//! put it back at the end.
//!
//! Two of the three documented themselves by naming a third ("mirrors the
//! spawn thunk", "mirrors `thunk::build_thunk`'s add-function / append /
//! position dance"), which is what a missing door reads like from inside.
//!
//! Forgetting the last step is the one that costs: the caller's next
//! instruction lands in the helper's body, the module still verifies, and the
//! program computes something else. `SynthFn` is `#[must_use]` and its `close`
//! consumes it, so the omission is a compile error instead.
//!
//! The rule is `add_function` itself, because that is the step none of the
//! four can be written without.
//!
//! [`SynthFn`]: axle_codegen_llvm_kernel::regions::SynthFn

use syn::visit::{self, Visit};

use super::{impl_item_is_test_gated, item_is_test_gated, line_of, Pass};
use crate::corpus::Corpus;
use crate::report::{Finding, Report, Rule};

/// The crate this rule is about.
const CRATE: &str = "axle_codegen";

/// The call that brings a function into the module.
const ADD: &str = "add_function";

/// The two production sites that declare a function which is *not* a
/// synthesised helper, and so have nothing to hand `SynthFn`.
const WHITELIST: &[&str] = &[
    // The user-function door: it declares what the HIR holds, keyed by
    // `FunctionId`, and chooses the linkage from whether the function is
    // exported — a decision `SynthFn` deliberately does not offer.
    "crates/3-codegen/axle_codegen/src/hir_codegen/functions/declare.rs",
    // Runtime and stdlib externs: declarations with no body, whose linkage is
    // external by definition because the symbol is resolved at link time.
    "crates/3-codegen/axle_codegen/src/hir_codegen/ctx/runtime_decl.rs",
];

pub struct SynthFnOutsideRegion;

impl Pass for SynthFnOutsideRegion {
    fn rule(&self) -> Rule {
        Rule::SynthFnOutsideRegion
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
            for line in walk.out {
                report.push(Finding {
                    rule: Rule::SynthFnOutsideRegion,
                    file: file.path.clone(),
                    line,
                    found: format!(".{ADD}(…)"),
                    remedy: "open a `SynthFn` instead — it declares the helper `Internal`, \
                             opens its entry block, and its `close` puts the caller's \
                             insertion point back, which is the step whose omission \
                             nothing reports"
                        .to_string(),
                });
            }
        }
    }
}

struct Walk {
    out: Vec<usize>,
}

impl<'ast> Visit<'ast> for Walk {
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

    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        if call.method == ADD {
            self.out.push(line_of(call.method.span()));
        }
        visit::visit_expr_method_call(self, call);
    }
}
