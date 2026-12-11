//! Editor lints computed from the HIR — diagnostics the compiler itself
//! doesn't emit (it returns only hard errors).
//!
//! - **unused** local / parameter (never read or written) — tagged
//!   `Unnecessary` so editors grey it out;
//! - **`var` never reassigned** — a `var` binding sema proved is never written
//!   and never `&`-taken (`slot_class == Direct`), so it can be a `let`.
//!
//! Both are computed only when sema succeeded (the HIR is present), so the
//! usage walk runs on a well-formed program. Findings are filtered to the
//! file being published.

use std::collections::HashSet;

use tower_lsp::lsp_types::DiagnosticSeverity;

use axle_diagnostics::{SourceId, Span};
use axle_hir_core::naming;
use axle_hir_core::verdict::SlotClass;

use axle_ast::declaration::Mutability;
use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, walk_hir_function, walk_hir_stmt, HirVisit};

/// Diagnostic `code` for an unused binding.
pub const UNUSED: &str = "axle.unused";
/// Diagnostic `code` for a `var` the body never reassigns.
pub const UNUSED_VAR: &str = "axle.unused-var";

/// A computed editor lint (not a sema error).
pub struct Lint {
    pub span: Span,
    pub message: String,
    pub severity: DiagnosticSeverity,
    /// `true` → tag the diagnostic `Unnecessary` (editors grey it out).
    pub unnecessary: bool,
    /// Stable code so a code action can recognise the lint.
    pub code: &'static str,
}

/// Compute the lints for every user function whose body lives in
/// `source` (a multi-file unit only lints the file being published).
pub fn collect(hir: &HirProgram, source: SourceId) -> Vec<Lint> {
    let mut out = Vec::new();
    for f in &hir.functions {
        if f.span.source() != source || naming::is_synthetic_function(&f.name) {
            continue;
        }
        lint_function(hir, f, source, &mut out);
    }
    out
}

fn lint_function(hir: &HirProgram, f: &HirFunction, source: SourceId, out: &mut Vec<Lint>) {
    let mut usage = Usage {
        hir,
        locals: HashSet::new(),
        params: HashSet::new(),
        var_locals: HashSet::new(),
    };
    walk_hir_function(&mut usage, f);

    for p in &f.params {
        if p.span.source() != source || skip_name(&p.name) {
            continue;
        }
        if !usage.params.contains(&p.id.0) {
            out.push(Lint {
                span: p.span,
                message: format!("unused parameter `{}` (prefix with `_` to silence)", p.name),
                severity: DiagnosticSeverity::WARNING,
                unnecessary: true,
                code: UNUSED,
            });
        }
    }

    for l in &f.locals {
        if l.span.source() != source || skip_name(&l.name) {
            continue;
        }
        if !usage.locals.contains(&l.id.0) {
            out.push(Lint {
                span: l.span,
                message: format!("unused variable `{}` (prefix with `_` to silence)", l.name),
                severity: DiagnosticSeverity::WARNING,
                unnecessary: true,
                code: UNUSED,
            });
            continue;
        }
        // A `var` sema proved is never written and never address-taken
        // (`slot_class == Direct`): the keyword says the binding changes, and
        // nothing does, so a `let` says the same with the stronger promise.
        if usage.var_locals.contains(&l.id.0) && l.slot_class == SlotClass::Direct {
            out.push(Lint {
                span: l.span,
                message: format!(
                    "`{}` is declared `var` but never reassigned — make it a `let`",
                    l.name
                ),
                severity: DiagnosticSeverity::HINT,
                unnecessary: false,
                code: UNUSED_VAR,
            });
        }
    }
}

/// Bindings named `_` / `_foo`, a compiler-synthesised name, and the implicit
/// `self` receiver, are intentionally allowed to be unused.
fn skip_name(name: &str) -> bool {
    name.starts_with('_') || naming::is_internal(name) || name == naming::SELF_PARAM_NAME
}

/// References gathered from one function body (including the bodies of
/// the lambdas it spawns — they live on `HirProgram.lambdas`, not inline
/// in the expression tree, so the walker descends into them explicitly).
struct Usage<'a> {
    hir: &'a HirProgram,
    /// Local ids that are read or written anywhere.
    locals: HashSet<u32>,
    /// Param ids that are read or written anywhere.
    params: HashSet<u32>,
    /// Local ids introduced by a `var` declaration.
    var_locals: HashSet<u32>,
}

impl HirVisit for Usage<'_> {
    fn visit_stmt(&mut self, s: &HirStmt) {
        if let HirStmtKind::VariableDecl(d) = &s.kind {
            if d.mutability == Mutability::Mutable {
                self.var_locals.insert(d.local.0);
            }
        }
        walk_hir_stmt(self, s);
    }

    fn visit_expr(&mut self, e: &HirExpr) {
        match &e.kind {
            HirExprKind::Local(id) => {
                self.locals.insert(id.0);
            }
            HirExprKind::Param(id) => {
                self.params.insert(id.0);
            }
            HirExprKind::Lambda(id) => {
                if let Some(l) = self.hir.lambdas.get(id.0 as usize) {
                    axle_hir::visitor::walk_hir_lambda(self, l);
                }
            }
            _ => {}
        }
        // An assignment target is a use too (read-modify-write for
        // compound / inc-dec; a plain store keeps the binding "referenced"
        // so only never-mentioned bindings are flagged unused).
        if let Some(lv) = e.lvalue_write_target() {
            match lv {
                HirLValue::Local(id) => {
                    self.locals.insert(id.0);
                }
                HirLValue::Param(id) => {
                    self.params.insert(id.0);
                }
                _ => {}
            }
        }
        walk_hir_expr(self, e);
    }
}
