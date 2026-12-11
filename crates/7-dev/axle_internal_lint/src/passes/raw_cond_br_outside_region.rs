//! A two-way branch in codegen is opened by a kernel region, not written by
//! hand.
//!
//! The regions — `CondBranch`, `CondGuard`, `NullGuard`, `GuardChain`,
//! `FastPath`, `CountedLoop`, `TagSwitch` — each hold one property a hand-rolled copy
//! loses silently: a φ incoming names the block an arm *ends* in and not the
//! one it started in, an arm that returned owes no incoming and no branch, an
//! unreached join is capped rather than left without a terminator, and the
//! whole region is `#[must_use]` so an unsealed arm is a compile error instead
//! of a block LLVM rejects far from the site that built it.
//!
//! Every one of those is invisible to a green build: the copy verifies for the
//! shapes the author had in mind and breaks on the one they did not. So the
//! `cond_br` itself is what the rule asks about — it is the instruction those
//! regions exist to own, and a site that emits it directly has stepped outside
//! all of them.
//!
//! The whitelist holds six files, each emitting a shape no region models —
//! and modelling them would mean an engine with one consumer, which is how
//! `CountedLoop` came to sit unused beside three hand-rolled copies of its own
//! shape. Each entry names what its branch does that a region does not.

use syn::visit::{self, Visit};

use super::{impl_item_is_test_gated, item_is_test_gated, line_of, Pass};
use crate::corpus::Corpus;
use crate::report::{Finding, Report, Rule};

/// The crate this rule is about.
///
/// `axle_codegen_llvm_kernel` is excluded by construction: the regions are written
/// there, and each one ends in the `cond_br` this rule keeps out of its
/// callers.
const CRATE: &str = "axle_codegen";

/// The builder method every two-way region ends in.
const BRANCH: &str = "cond_br";

/// The sites that emit their own two-way branch, and what each holds that no
/// region does.
///
/// Repository-relative, forward slashes. A file joins this list only when the
/// shape it emits has no region — never to silence one that has.
const WHITELIST: &[&str] = &[
    // The loop-condition branch: a region owns both edges of the branch it
    // emits, and a loop's back edge is closed much later, by the body.
    // CountedLoop models the counted form — the half where the kernel does own
    // the latch.
    "crates/3-codegen/axle_codegen/src/hir_codegen/loops/emit.rs",
    "crates/3-codegen/axle_codegen/src/hir_codegen/loops/range/compare.rs",
    // The inclusive range's wrap-exit: the step that leaves the counter type's
    // domain leaves the loop. Both edges are the loop's own blocks — the exit
    // and the header — and the body closes them long after this branch, so
    // there is no join for a region to seal. Same shape as the loop-condition
    // branch above, on the other side of the body.
    "crates/3-codegen/axle_codegen/src/hir_codegen/loops/range/latch.rs",
    // Test chains with no shared hit: n tests where a failure falls to the
    // *next test's* block rather than to a join, and only the last failure
    // reaches a terminal. There is no merge for a region to seal, and no arm
    // that both sides reach — a linked list of tests, not the shared-hit shape
    // `GuardChain` models.
    "crates/3-codegen/axle_codegen/src/hir_codegen/exceptions/dispatch.rs",
    "crates/3-codegen/axle_codegen/src/hir_codegen/expr/match_expr.rs",
    // The join-step settle split, and only it: both arms continue into blocks
    // the *caller* fills after the split returns, so neither is sealed here and
    // there is no join to hand a region. The file's other branch is a
    // `CondGuard` — an entry is per file, so it names the branch it stands for.
    "crates/3-codegen/axle_codegen/src/hir_codegen/concurrency/join_resume.rs",
];

pub struct RawCondBrOutsideRegion;

impl Pass for RawCondBrOutsideRegion {
    fn rule(&self) -> Rule {
        Rule::RawCondBrOutsideRegion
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
                    rule: Rule::RawCondBrOutsideRegion,
                    file: file.path.clone(),
                    line,
                    found: format!(".{BRANCH}(…)"),
                    remedy: "open a kernel region instead — `CondBranch` for two arms that \
                             rejoin, `CondGuard` / `NullGuard` for one guarded body, \
                             `FastPath` for a hot path whose preconditions share a \
                             fallback, `CountedLoop` for a counted loop, `TagSwitch` for a \
                             tag. Each one seals its own φ and refuses to be dropped \
                             unsealed"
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
        if call.method == BRANCH {
            self.out.push(line_of(call.method.span()));
        }
        visit::visit_expr_method_call(self, call);
    }
}
