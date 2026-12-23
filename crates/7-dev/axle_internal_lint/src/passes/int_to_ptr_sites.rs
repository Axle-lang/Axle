//! The `int_to_ptr` sites — where codegen rebuilds a pointer from an integer.
//!
//! `inttoptr` gives LLVM an address with no provenance: every access through it
//! blocks the alias analysis, the hoisting and the vectoriser. Some sites are
//! frontiers where a real `i64` must become a pointer — the user's own
//! `Reinterpret` cast, the frame/coroutine `Abi64` decode, and the kernel's own
//! door — and the rest are a handle the code carried as an address (`atomic`,
//! `discard`, `await`). Each is legitimate and stays; what must not happen is a
//! new one appearing quietly, which is what this rule is for.
//!
//! A lint is the right home because the rule is a property of **code** — which
//! call expressions exist. The subject is the method call, so `int_to_ptr` in a
//! comment, in a doc example, or in the advice a diagnostic prints is not a
//! finding, and a receiver rustfmt broke onto its own line is still the same
//! call. A text scan answers neither.
//!
//! The round trip this rule is mostly about — `(p as i64 + k) as ptr<T>` — is
//! folded away in sema (`hir_passes::ptr_offset`). That fold removes the
//! *manufactured* one, from a plain offset; it does not remove the ones where an
//! address genuinely lives in an `i64` (a library's `Mem`-style field, which the
//! compiler never sees as a pointer), and it never will. So the count is not
//! zero, and the allow-list below is not a claim that it should be.

use syn::visit::{self, Visit};

use super::scope::{Scope, CODEGEN_AND_KERNEL};
use super::{impl_item_is_test_gated, item_is_test_gated, line_of, Pass};
use crate::corpus::Corpus;
use crate::report::{Finding, Report, Rule};

/// Reports every `int_to_ptr` / `build_int_to_ptr` call outside the allow-listed
/// door files (see [`DOORS`]).
pub struct IntToPtrSites;

const SCOPE: Scope = CODEGEN_AND_KERNEL;

/// The two spellings of the door — codegen's `ProgramCodegen::ir().int_to_ptr`,
/// and the kernel's raw builder behind it.
const NAMES: [&str; 2] = ["int_to_ptr", "build_int_to_ptr"];

/// The files that may hold the call, one per reason.
///
/// Each is a call site that stays: the user `Reinterpret` lowering
/// (`expr/casts.rs`, whose offset chains `hir_passes::ptr_offset` folds away
/// when it can), the three handle-as-address sites, the gather over raw
/// addresses (each lane reads through the address its program already cast to a
/// pointer, so no provenance exists to keep), the `Abi64` frame/coroutine
/// decode, and the kernel door that actually emits `inttoptr`. A *new* site
/// outside them is the finding — one line a reader must look at, rather than a
/// count nobody watches.
const DOORS: [&str; 7] = [
    "axle_codegen_lowering/src/expr/casts.rs",
    "axle_codegen_lowering/src/ops/atomic.rs",
    "axle_codegen_lowering/src/concurrency/launch/discard.rs",
    "axle_codegen_lowering/src/concurrency/await_op.rs",
    "axle_codegen_lowering/src/vector_builtins/buffers/gather_raw.rs",
    "axle_codegen_llvm_kernel/src/builder/operators/abi64.rs",
    "axle_codegen_llvm_kernel/src/builder/operators/casts.rs",
];

impl Pass for IntToPtrSites {
    fn rule(&self) -> Rule {
        Rule::IntToPtrSites
    }

    fn run(&self, corpus: &Corpus, report: &mut Report) {
        for file in corpus.production() {
            if !SCOPE.covers(file) {
                continue;
            }

            let path = file.path.to_string_lossy().replace('\\', "/");
            if DOORS.iter().any(|d| path.contains(d)) {
                continue;
            }

            let mut walk = SiteWalk::default();
            walk.visit_file(&file.ast);
            for (line, found) in walk.out {
                report.push(Finding {
                    rule: Rule::IntToPtrSites,
                    file: file.path.clone(),
                    line,
                    found,
                    remedy: "a compiler-side address rebuilt from an integer loses its \
                             provenance. If the `i64` is a real frontier (`Abi64` decode, a \
                             handle carried as an address), add the file to the door list in \
                             `int_to_ptr_sites.rs` and say why; if it is a plain pointer \
                             offset, fold it in `hir_passes::ptr_offset` so codegen emits an \
                             in-bounds GEP instead"
                        .to_string(),
                });
            }
        }
    }
}

/// Every `int_to_ptr` / `build_int_to_ptr` call in one file, with its line.
///
/// `#[cfg(test)]` items are skipped structurally, so a fixture that spells the
/// call and asserts on it is not itself a site.
#[derive(Default)]
struct SiteWalk {
    out: Vec<(usize, String)>,
}

impl<'ast> Visit<'ast> for SiteWalk {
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
        let name = call.method.to_string();
        if NAMES.contains(&name.as_str()) {
            self.out
                .push((line_of(call.method.span()), format!(".{name}(…)")));
        }
        visit::visit_expr_method_call(self, call);
    }
}
