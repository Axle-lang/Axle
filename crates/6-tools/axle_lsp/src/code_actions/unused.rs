//! Quick fixes for the `axle.unused` editor lint (an unused local /
//! parameter the LSP flags via [`crate::diagnostics::lints::UNUSED`]).
//!
//! Two actions, keyed off the lint diagnostic:
//! - **Prefix with `_`** — insert `_` at the binding's identifier, silencing
//!   the lint without removing the binding. Offered for both an unused local
//!   and an unused parameter.
//! - **Remove unused `<name>`** — delete the `let … ;` declaration of an
//!   unused local. When the initialiser has an effect (a call, an
//!   allocation, an assignment) the statement is replaced by the initialiser
//!   alone, so the effect still runs. Deleting a parameter would change the
//!   signature, so none is offered for one.
//!
//! The identifier comes from the lexer's tokens over the diagnostic's range
//! ([`BindingSite`]); the lint's own range is the whole declaration, and
//! inserting at its start would land before `let` or `mut`.

use tower_lsp::lsp_types::{CodeAction, Diagnostic, Range, TextEdit, Url};

use axle_diagnostics::{SourceId, Span};

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::HirProgram;
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_program, walk_hir_stmt, HirVisit};

use super::binding_site::BindingSite;
use super::edit::{CodeActionBuilder, Preference};
use crate::session::document::Document;

/// Build the quick fixes for one `axle.unused` diagnostic. Always offers the
/// `_`-prefix; adds the removal only for a local whose declaration the HIR
/// locates.
pub(crate) fn actions(doc: &Document, diag: &Diagnostic, uri: &Url) -> Vec<CodeAction> {
    let Some(site) = BindingSite::of_diagnostic(doc, diag) else {
        return Vec::new();
    };
    let prefix = site.prefix_action(doc, diag, uri);
    let removal = site
        .is_local()
        .then(|| site.remove_action(doc, diag, uri))
        .flatten();
    prefix.into_iter().chain(removal).collect()
}

impl BindingSite {
    /// Insert `_` immediately before the binding's identifier.
    fn prefix_action(&self, doc: &Document, diag: &Diagnostic, uri: &Url) -> Option<CodeAction> {
        let at = doc.lsp_range_of(self.name_span)?.start;
        let insertion = TextEdit {
            range: Range { start: at, end: at },
            new_text: "_".to_string(),
        };
        Some(
            CodeActionBuilder::quick_fix("Prefix with `_`")
                .fixing(diag)
                .editing(uri, vec![insertion])
                .ranked(Preference::Preferred)
                .build(),
        )
    }

    /// Remove the declaration of an unused local, keeping an initialiser that
    /// has an effect. `None` — no action offered — when the declaration
    /// statement can't be located in the current analysis or its range can't
    /// be mapped, so a removal is only ever surfaced with a well-formed edit.
    fn remove_action(&self, doc: &Document, diag: &Diagnostic, uri: &Url) -> Option<CodeAction> {
        let (report, analysis) = doc.current_analysis()?;
        let declaration = Declaration::find(
            &analysis.hir,
            report.source_id,
            self.range_start,
            &self.name,
        )?;
        let name = &self.name;
        let (title, replacement) = match declaration.initialiser {
            Some(init) if !init.is_effect_free => {
                let mut kept = doc
                    .rope
                    .get_byte_slice(init.start as usize..declaration.statement.end() as usize)?
                    .to_string();
                // The expression statement must stay terminated whether or not
                // the declaration's span included its `;`.
                if !kept.trim_end().ends_with(';') {
                    kept.push(';');
                }
                (
                    format!("Remove unused `{name}`, keep its initialiser"),
                    kept,
                )
            }
            Some(_) | None => (format!("Remove unused `{name}`"), String::new()),
        };
        let edit = TextEdit {
            range: doc.lsp_range_of(declaration.statement)?,
            new_text: replacement,
        };
        Some(
            CodeActionBuilder::quick_fix(title)
                .fixing(diag)
                .editing(uri, vec![edit])
                .build(),
        )
    }
}

/// A `let` / `var` statement found in the HIR.
struct Declaration {
    /// The whole statement, `let` through `;`.
    statement: Span,
    initialiser: Option<Initialiser>,
}

/// What the removal needs to know about a declaration's initialiser.
struct Initialiser {
    /// Byte offset where the initialiser expression starts.
    start: u32,
    /// `true` when evaluating it can have no effect, so dropping it is safe.
    is_effect_free: bool,
}

impl Declaration {
    /// The declaration statement that introduces `name` and encloses `offset`,
    /// in document `source`. `None` when the HIR holds no such statement.
    fn find(hir: &HirProgram, source: SourceId, offset: u32, name: &str) -> Option<Self> {
        let mut finder = DeclFinder {
            source,
            offset,
            name,
            found: None,
        };
        walk_hir_program(&mut finder, hir);
        finder.found
    }
}

struct DeclFinder<'a> {
    source: SourceId,
    offset: u32,
    name: &'a str,
    found: Option<Declaration>,
}

impl HirVisit for DeclFinder<'_> {
    fn visit_stmt(&mut self, s: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &s.kind {
            if self.found.is_none()
                && s.span.contains(self.source, self.offset)
                && decl.name == self.name
            {
                self.found = Some(Declaration {
                    statement: s.span,
                    initialiser: decl.init.as_ref().map(|init| Initialiser {
                        start: init.span.start(),
                        is_effect_free: is_effect_free(init),
                    }),
                });
            }
        }
        walk_hir_stmt(self, s);
    }
}

/// Whether evaluating `expr` can have no effect: a literal or a plain read
/// of a binding. Every other form (a call, an allocation, an assignment, an
/// operator that can trap) is treated as having one, so a removal keeps it.
fn is_effect_free(expr: &HirExpr) -> bool {
    matches!(
        expr.kind,
        HirExprKind::IntLiteral(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::StringLiteral(_)
            | HirExprKind::NullLiteral
            | HirExprKind::Local(_)
            | HirExprKind::Param(_)
            | HirExprKind::SelfExpr
    )
}
