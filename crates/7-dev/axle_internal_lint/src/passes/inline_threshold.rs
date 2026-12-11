//! CONV-007 — a routing threshold two phases must share is declared once.
//!
//! `STACK_ALLOC_BYTES_MAX`, `MEMCPY_INLINE_MAX_BYTES`, `HUGE_PAGE_MIN_BYTES` and
//! their kind decide where a value is allocated and how it is copied. Sema
//! routes by one and codegen emits by the other, so a local copy is not a
//! duplicated number: it is a program whose allocation and whose free were
//! decided against two different answers. The one home is
//! `axle_common::limits`.
//!
//! # The list is read, not written
//!
//! The rule reports a `const` **whose name `limits.rs` already declares**. That
//! makes the SSOT its own subject list: a threshold added there is covered the
//! moment it lands, and nothing here has to be kept in step with it.
//!
//! The alternative is guessing at the shape of the name, and guessing fails in
//! both directions at once. A suffix list (`_MAX_BYTES`, `_MAX_DEPTH`,
//! `_THRESHOLD`, …) reads most of the bounds in `limits.rs` as ordinary
//! constants — `STACK_ALLOC_BYTES_MAX` among them, which is the
//! constant CONV-007's own example names. Widening it to any name carrying
//! `MAX` / `MIN` / `LIMIT` then reports every crate-local cap in the tree: the
//! lexer's longest literal, a layout pass's recursion bound, the runtime's
//! `MAX_PATH_BYTES`. None of those is shared with a second phase, and a rule
//! that reports twenty correct constants is a rule somebody silences.
//!
//! What the narrowing costs is a *new* shared threshold introduced twice at
//! once, in two crates and never in `limits.rs`. That shape is a review's to
//! catch. What it buys is that every report is a real duplicate of a real
//! SSOT entry — the drift the convention was written for.
//!
//! # A copy, not a derivation
//!
//! `const REFCOUNT_LAST_DROP: u64 = limits::REFCOUNT_LAST_DROP as u64;` carries
//! the canonical name and cannot drift from it: it *is* the canonical constant,
//! widened at the one site that needs the other type. What can drift is a
//! second literal. So the initialiser is read, and a `const` that names
//! `limits::<the same constant>` is a local alias rather than a copy.
//!
//! # A declaration, not a line that looks like one
//!
//! Asked of the **item**, so a `const` inside a `#[cfg(test)]` module is not
//! one (a test setting its own scratch bound is the point of a scratch bound),
//! and neither is the name in a doc comment nor a `let` binding the value to
//! read it twice.

use std::collections::BTreeSet;

use super::{item_is_test_gated, line_of, Pass};
use crate::corpus::Corpus;
use crate::report::{Finding, Report, Rule};

pub struct InlineThreshold;

/// The canonical home — the file whose constants are the subject list.
const CANONICAL: &str = "axle_common/src/limits.rs";

/// Where a name from that list may legitimately be declared a second time.
///
/// `axle_runtime` is the bottom of the stack and carries no `axle_common`
/// dependency at runtime, so its allocator bound ships standalone; `axle_bench`
/// is a harness setting its own scratch limits. The L0 kernels are here for a
/// different reason and it is the stronger one: R-09 forbids a kernel to read
/// `axle_common::limits` at all, so telling it to move a bound there would be
/// telling it to break the layering.
const EXEMPT: &[&str] = &[
    "axle_runtime/src/mem/heap/memory.rs",
    "axle_bench/",
    "axle_sema_kernel/",
    "axle_codegen_llvm_kernel/",
];

impl Pass for InlineThreshold {
    fn rule(&self) -> Rule {
        Rule::InlineThreshold
    }

    fn run(&self, corpus: &Corpus, report: &mut Report) {
        let canonical = canonical_names(corpus);
        if canonical.is_empty() {
            // The subject list is empty, so every comparison below answers no.
            // Reported rather than passed over: a rule with nothing to look for
            // must not read as a rule that looked and found nothing.
            report.push(Finding {
                rule: Rule::InlineThreshold,
                file: CANONICAL.into(),
                line: 0,
                found: "no `pub const` read from the canonical limits file".to_string(),
                remedy: "this rule's subject list is the constants `axle_common::limits` \
                         declares; an empty list means the file moved or did not parse, \
                         and the rule is checking nothing"
                    .to_string(),
            });
            return;
        }

        for file in corpus.production() {
            let path = file.path.to_string_lossy().replace('\\', "/");
            if path.contains(CANONICAL) || EXEMPT.iter().any(|e| path.contains(e)) {
                continue;
            }
            for item in &file.ast.items {
                if item_is_test_gated(item) {
                    continue;
                }
                let syn::Item::Const(c) = item else {
                    continue;
                };
                let name = c.ident.to_string();
                if !canonical.contains(&name) || derives_from_limits(&c.expr, &name) {
                    continue;
                }
                report.push(Finding {
                    rule: Rule::InlineThreshold,
                    file: file.path.clone(),
                    line: line_of(c.ident.span()),
                    found: format!("const {name}"),
                    remedy: format!(
                        "`axle_common::limits::{name}` already declares this; import it \
                         instead. A second declaration drifts, and the two phases then \
                         route one decision two ways"
                    ),
                });
            }
        }
    }
}

/// Whether `expr` reads `limits::<name>` — the alias shape, which is the
/// canonical constant under a second type rather than a second value.
fn derives_from_limits(expr: &syn::Expr, name: &str) -> bool {
    struct Walk<'a> {
        name: &'a str,
        found: bool,
    }
    impl<'ast> syn::visit::Visit<'ast> for Walk<'_> {
        fn visit_path(&mut self, path: &'ast syn::Path) {
            let segments: Vec<String> = path.segments.iter().map(|s| s.ident.to_string()).collect();
            if segments.len() >= 2
                && segments[segments.len() - 1] == self.name
                && segments[segments.len() - 2] == "limits"
            {
                self.found = true;
            }
            syn::visit::visit_path(self, path);
        }
    }
    let mut w = Walk { name, found: false };
    syn::visit::Visit::visit_expr(&mut w, expr);
    w.found
}

/// Every `pub const` `axle_common::limits` declares — the subject list.
fn canonical_names(corpus: &Corpus) -> BTreeSet<String> {
    corpus
        .production()
        .filter(|f| {
            f.path
                .to_string_lossy()
                .replace('\\', "/")
                .contains(CANONICAL)
        })
        .flat_map(|f| &f.ast.items)
        .filter_map(|item| match item {
            syn::Item::Const(c) if matches!(c.vis, syn::Visibility::Public(_)) => {
                Some(c.ident.to_string())
            }
            _ => None,
        })
        .collect()
}
