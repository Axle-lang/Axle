//! CONV-005 / CONV-006 — an ABI symbol and an LLVM label are written once.
//!
//! Every `__axle_*` FFI symbol is a `pub const` in `axle_common::abi`, and
//! every label handed to inkwell comes from `axle_codegen_lowering::labels`. A literal
//! spelled at the call site is a second copy of a name the linker resolves:
//! rename the runtime symbol and the build fails, or worse links the wrong
//! one; respell a label and the naming convention contradicts itself at the
//! first refactor.
//!
//! # A literal, not a word
//!
//! This is the rule where the text scanner had the least room. It matched
//! `"__axle_…"` and a dot-separated lowercase chain **anywhere in the line**,
//! then subtracted lines beginning with `//`. So a doc comment naming the
//! symbol it declares, a diagnostic message quoting a label, and a `#[link_name]`
//! attribute were all findings, and the two gates carried two more exclusion
//! greps to make the report bearable.
//!
//! Here a finding is a **string literal**, which prose cannot produce, and the
//! declaring modules — `labels/` and `abi/` — are skipped by name.
//!
//! # The two halves are not the same rule, and the difference is the fix
//!
//! An **ABI symbol** has exactly one home, `axle_common::abi`. A second copy is
//! a violation wherever it is written, a local `const` included: the point is
//! that renaming the runtime symbol propagates mechanically, and a private
//! constant does not receive that rename.
//!
//! A **label** may be named locally — the kernel is language-agnostic and
//! cannot reach `labels/`, so a file-local `const NAME: &str = …` is exactly
//! the prescribed fix. What is forbidden is spelling one **inline at the call**,
//! where the vocabulary has no author. So the label half asks whether the
//! literal sits in argument position, which is the structural form of the
//! `[(,]` prefix a text pattern would key on.

use syn::punctuated::Punctuated;
use syn::token::Comma;
use syn::visit::{self, Visit};
use syn::{Expr, Lit};

use super::scope::{ABI_WRITERS, CODEGEN_AND_KERNEL};
use super::{impl_item_is_test_gated, item_is_test_gated, line_of, Pass};
use crate::corpus::{Corpus, SourceFile};
use crate::report::{Finding, Report, Rule};

/// The files that *declare* the names, and so must hold them literally.
const SSOT: &[&str] = &[
    "crates/3-codegen/axle_codegen_lowering/src/labels",
    "crates/0-base/axle_common/src/abi",
];

pub struct InlineSymbolLiteral;

impl Pass for InlineSymbolLiteral {
    fn rule(&self) -> Rule {
        Rule::InlineSymbolLiteral
    }

    fn run(&self, corpus: &Corpus, report: &mut Report) {
        for file in corpus.production() {
            let abi = ABI_WRITERS.covers(file);
            let labels = CODEGEN_AND_KERNEL.covers(file);
            if !abi && !labels {
                continue;
            }
            if is_ssot(file) {
                continue;
            }
            let mut w = Walk {
                abi,
                labels,
                out: Vec::new(),
            };
            w.visit_file(&file.ast);
            for (line, found, what) in w.out {
                report.push(Finding {
                    rule: Rule::InlineSymbolLiteral,
                    file: file.path.clone(),
                    line,
                    found,
                    remedy: what,
                });
            }
        }
    }
}

fn is_ssot(file: &SourceFile) -> bool {
    let p = file.path.to_string_lossy().replace('\\', "/");
    SSOT.iter()
        .any(|s| p == *s || p.starts_with(&format!("{s}/")))
}

/// `true` for a runtime ABI symbol: `__axle_` followed by a name.
fn is_abi_symbol(v: &str) -> bool {
    v.strip_prefix("__axle_").is_some_and(|rest| {
        !rest.is_empty() && rest.chars().all(|c| c.is_alphanumeric() || c == '_')
    })
}

/// `true` for an emitted label: a dotted chain of lowercase segments, which is
/// what every value name, intrinsic and metadata scope in this codebase is —
/// `llvm.ctpop.i64`, `arena.fast.ptr`, `.str.7`.
///
/// The whole string is measured, never a prefix. Checking only for a leading
/// `llvm.` reported `"llvm.prefetch rw operand is 0 (read) or 1 (write)"`,
/// which is a diagnostic message about an intrinsic and not a label; a space
/// is what tells them apart, and asking the whole string is what notices it.
fn is_ll_label(v: &str) -> bool {
    let body = v.strip_prefix('.').unwrap_or(v);
    body.contains('.')
        && body.split('.').all(|seg| {
            !seg.is_empty()
                && seg
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        })
}

struct Walk {
    abi: bool,
    labels: bool,
    out: Vec<(usize, String, String)>,
}

impl Walk {
    /// The label half: a literal handed straight to a call is a spelling the
    /// vocabulary never saw. One bound to a `const` is the fix, not the fault.
    fn note_arguments(&mut self, args: &Punctuated<syn::Expr, Comma>) {
        if !self.labels {
            return;
        }
        for arg in args {
            // Through a borrow, because a label is routinely passed as `&name`.
            let inner = match arg {
                Expr::Reference(r) => &*r.expr,
                other => other,
            };
            let Expr::Lit(l) = inner else { continue };
            let Lit::Str(s) = &l.lit else { continue };
            let v = s.value();
            if is_ll_label(&v) {
                self.out.push((
                    line_of(s.span()),
                    format!("\"{v}\""),
                    "name the label once and pass the name: a `LL_*` const or an \
                     `ll_*` factory in `labels/`, or — in the kernel, which cannot \
                     reach it — a file-local `const NAME: &str`"
                        .to_string(),
                ));
            }
        }
    }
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

    /// The ABI half: a symbol name is a second copy wherever it is written,
    /// a local `const` included — a private copy does not receive the rename
    /// that makes the SSOT worth having.
    fn visit_expr_lit(&mut self, lit: &'ast syn::ExprLit) {
        if !self.abi {
            return;
        }
        let Lit::Str(s) = &lit.lit else {
            return;
        };
        let v = s.value();
        if is_abi_symbol(&v) {
            self.out.push((
                line_of(s.span()),
                format!("\"{v}\""),
                "import the `pub const` from `axle_common::abi` — a renamed runtime \
                 symbol must propagate mechanically"
                    .to_string(),
            ));
        }
    }

    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        self.note_arguments(&call.args);
        visit::visit_expr_call(self, call);
    }

    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        self.note_arguments(&call.args);
        visit::visit_expr_method_call(self, call);
    }
}
