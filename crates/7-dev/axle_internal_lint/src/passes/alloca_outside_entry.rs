//! Every stack allocation a generated function makes lives in its entry block.
//!
//! LLVM's `mem2reg` promotes an entry-block `alloca` to SSA and leaves every
//! other one alone, so an `alloca` emitted inside a loop body allocates a fresh
//! slot per iteration and the generated program overflows its stack after
//! enough of them. The one door is `ProgramCodegen::entry_slot`
//! (`axle_codegen_lowering/src/alloc/stack.rs`), which routes through the kernel's
//! `FnBuilder::alloca_in_entry`; `slot_in_entry` is the same door for a caller
//! that wants the typed `Addr` straight.
//!
//! # A call, not the characters that spell one
//!
//! The text `.alloca(` appears in this file's own prose, in the remedy the
//! report prints, and in every comment that explains the rule. The question
//! asked here is whether a method named `alloca` is *called*, which a comment
//! and a string literal are not at any spelling — and which a receiver rustfmt
//! broke onto its own line still is.
//!
//! `alloca_in_entry` and `slot_in_entry` are different method names rather than
//! the same name with a suffix to exclude, so nothing has to be written down
//! about them.

use syn::visit::{self, Visit};

use super::scope::{Scope, CODEGEN};
use super::{impl_item_is_test_gated, item_is_test_gated, line_of, Pass};
use crate::corpus::Corpus;
use crate::report::{Finding, Report, Rule};

pub struct AllocaOutsideEntry;

const SCOPE: Scope = CODEGEN;

/// The file that owns entry-block placement — the only place the raw call is
/// the right one.
const DOOR: &str = "axle_codegen_lowering/src/alloc/stack.rs";

impl Pass for AllocaOutsideEntry {
    fn rule(&self) -> Rule {
        Rule::AllocaOutsideEntry
    }

    fn run(&self, corpus: &Corpus, report: &mut Report) {
        for file in corpus.production() {
            if !SCOPE.covers(file) {
                continue;
            }
            if file
                .path
                .to_string_lossy()
                .replace('\\', "/")
                .contains(DOOR)
            {
                continue;
            }
            let mut v = Walk { out: Vec::new() };
            v.visit_file(&file.ast);
            for line in v.out {
                report.push(Finding {
                    rule: Rule::AllocaOutsideEntry,
                    file: file.path.clone(),
                    line,
                    found: ".alloca(…)".to_string(),
                    remedy: "allocate through `cg.entry_slot(ty, name)` \
                             (`axle_codegen_lowering/src/alloc/stack.rs`), which places the slot in the \
                             function's entry block; a body-positioned one re-allocates \
                             per loop iteration and overflows the stack"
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
        if call.method == "alloca" {
            self.out.push(line_of(call.method.span()));
        }
        visit::visit_expr_method_call(self, call);
    }
}
