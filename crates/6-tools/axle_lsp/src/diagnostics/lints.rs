//! Editor lints computed from the HIR — diagnostics the compiler itself
//! doesn't emit (it returns only hard errors).
//!
//! - **unused** local / parameter (never read or written) — tagged
//!   `Unnecessary` so editors grey it out;
//! - **`var` never reassigned** — a `var` binding sema proved is never written
//!   and never `&`-taken (`slot_class == Direct`), so it can be a `let`.
//!
//! Both speak only of a body sema accepted whole. Findings are filtered to the
//! file being published.

use std::collections::HashSet;

use tower_lsp::lsp_types::{DiagnosticSeverity, DiagnosticTag};

use axle_common::Mutability;
use axle_diagnostics::{SourceId, Span};
use axle_hir_core::ids::{LocalId, ParamId};
use axle_hir_core::naming;
use axle_hir_core::verdict::SlotClass;

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};
use axle_hir::program::{HirFunction, HirLocal, HirProgram};
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, walk_hir_function, walk_hir_stmt, HirVisit};

use axle_sema::SemanticError;

/// Diagnostic `code` for an unused binding.
pub const UNUSED: &str = "axle.unused";
/// Diagnostic `code` for a `var` the body never reassigns.
pub const UNUSED_VAR: &str = "axle.unused-var";

/// A computed editor lint (not a sema error).
pub struct Lint {
    pub span: Span,
    pub message: String,
    pub finding: Finding,
}

/// What a lint found, which decides how the editor shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Finding {
    /// Nothing mentions the binding: the editor greys it out.
    UnusedBinding,
    /// A `var` nothing reassigns: a hint, the code is right as it is.
    NeverReassigned,
}

impl Finding {
    /// The stable code a code action recognises the lint by.
    pub fn code(self) -> &'static str {
        match self {
            Finding::UnusedBinding => UNUSED,
            Finding::NeverReassigned => UNUSED_VAR,
        }
    }

    pub fn severity(self) -> DiagnosticSeverity {
        match self {
            Finding::UnusedBinding => DiagnosticSeverity::WARNING,
            Finding::NeverReassigned => DiagnosticSeverity::HINT,
        }
    }

    pub fn tags(self) -> Option<Vec<DiagnosticTag>> {
        match self {
            Finding::UnusedBinding => Some(vec![DiagnosticTag::UNNECESSARY]),
            Finding::NeverReassigned => None,
        }
    }
}

impl Lint {
    fn unused(noun: &str, name: &str, span: Span) -> Self {
        Self {
            span,
            message: format!("unused {noun} `{name}` (prefix with `_` to silence)"),
            finding: Finding::UnusedBinding,
        }
    }

    fn never_reassigned(name: &str, span: Span) -> Self {
        Self {
            span,
            message: format!("`{name}` is declared `var` but never reassigned — make it a `let`"),
            finding: Finding::NeverReassigned,
        }
    }
}

/// The lints of the functions written in `source`.
///
/// A native function has no body, so nothing can be said of its parameters. Neither
/// can anything of a body the compiler refused a part of: what it could not read is
/// not in the program, and the use of a binding may be there.
pub fn collect(hir: &HirProgram, source: SourceId, errors: &[SemanticError]) -> Vec<Lint> {
    let is_refused = |f: &HirFunction| {
        let mut places = errors.iter().map(|error| error.span);
        places.any(|at| f.body.span.contains(at.source(), at.start()))
    };
    hir.functions_written_in(source)
        .filter(|f| !f.is_native && !is_refused(f))
        .flat_map(|f| lint_function(f, source))
        .collect()
}

fn lint_function(f: &HirFunction, source: SourceId) -> Vec<Lint> {
    let mut usage = Usage::default();
    walk_hir_function(&mut usage, f);

    let parameters = f
        .params
        .iter()
        .filter(|p| p.span.source() == source && !may_be_unused(&p.name))
        .filter(|p| !usage.params.contains(&p.id))
        .map(|p| Lint::unused("parameter", &p.name, p.span));

    let locals = f
        .locals
        .iter()
        .filter(|l| l.span.source() == source && !may_be_unused(&l.name))
        .filter_map(|l| usage.finding_on(l));

    parameters.chain(locals).collect()
}

/// Bindings named `_` / `_foo`, a compiler-synthesised name, and the implicit
/// `self` receiver, are intentionally allowed to be unused.
fn may_be_unused(name: &str) -> bool {
    name.starts_with('_') || naming::is_internal(name) || name == naming::SELF_PARAM_NAME
}

/// References gathered from one function body.
#[derive(Default)]
struct Usage {
    /// The locals read or written anywhere.
    locals: HashSet<LocalId>,
    /// The parameters read or written anywhere.
    params: HashSet<ParamId>,
    /// The locals a `var` declaration introduced.
    var_locals: HashSet<LocalId>,
}

impl Usage {
    /// What there is to say about `local`. A slot sema kept direct is never
    /// written after its declaration and never address-taken, so its `var`
    /// promises a change that does not come.
    fn finding_on(&self, local: &HirLocal) -> Option<Lint> {
        if !self.locals.contains(&local.id) {
            return Some(Lint::unused("variable", &local.name, local.span));
        }
        let never_written = local.slot_class == SlotClass::Direct;
        (never_written && self.var_locals.contains(&local.id))
            .then(|| Lint::never_reassigned(&local.name, local.span))
    }
}

impl HirVisit for Usage {
    fn visit_stmt(&mut self, s: &HirStmt) {
        if let HirStmtKind::VariableDecl(d) = &s.kind {
            if d.mutability == Mutability::Mutable {
                self.var_locals.insert(d.local);
            }
        }
        walk_hir_stmt(self, s);
    }

    /// An assignment target counts as a use: only a binding nothing mentions is
    /// unused.
    fn visit_expr(&mut self, e: &HirExpr) {
        match &e.kind {
            HirExprKind::Local(id) => {
                self.locals.insert(*id);
            }
            HirExprKind::Param(id) => {
                self.params.insert(*id);
            }
            _ => {}
        }
        match e.lvalue_write_target() {
            Some(HirLValue::Local(id)) => {
                self.locals.insert(*id);
            }
            Some(HirLValue::Param(id)) => {
                self.params.insert(*id);
            }
            _ => {}
        }
        walk_hir_expr(self, e);
    }
}
