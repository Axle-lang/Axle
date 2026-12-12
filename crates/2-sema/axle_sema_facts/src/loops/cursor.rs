//! The locals a loop body moves by a fixed amount once per iteration
//! (**cursors**), and the ones it derives afresh each iteration from a single
//! initialiser (**derived locals**) — the two shapes an index is written through
//! when it is not the induction itself.
//!
//! `source = source + 3` after three reads of `pixels[source + k]`, `input += 2`
//! in a downsampler, `out[pos++] = v`: each moves one local by a literal once per
//! iteration, so its value on iteration `j` is its value at entry plus `k·j`.
//! `let line = (top + y) * width + left` recomputes one local from the
//! iteration's counters.
//!
//! Raw facts only. A cursor's increment is found at the **top level** of the
//! body — a statement that runs on every iteration of a body with no early exit
//! — and nowhere else writes the local; whether the body has no early exit, and
//! what a read before or after the increment is worth, are the consumer's.
//!
//! # Which way it errs
//!
//! A local is reported only when its single write is found and counted over
//! the whole region (body, nested scopes, and the extra expressions a `for`
//! header evaluates each iteration). A second write, an `&`, or an increment
//! under a branch leaves it unreported, which keeps the guards it would have
//! let go.

use axle_hir_core::ids::LocalId;
use axle_hir_core::ops::IncDecOp;
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, HirVisit};

use super::counted::{step_delta, writes_in_block};
use crate::place::addr_taken::AddressTaken;

/// How a cursor's single increment is spelled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CursorStep {
    /// A statement of its own: `c = c + k`, `c += k`, `c++`.
    Statement,
    /// `c++` / `c--` inside an expression: the read is the value before the step.
    PostInExpr,
    /// `++c` / `--c` inside an expression: the read is the value after the step.
    PreInExpr,
}

/// A local moved by the literal `step` exactly once per iteration.
#[derive(Clone, Debug)]
pub struct Cursor {
    pub local: LocalId,
    /// The local's declared type, read from the caller's locals table.
    pub ty: HirType,
    pub step: i128,
    /// Top-level position of the increment in the body (`stmts.len()` is the
    /// body's tail).
    pub at: usize,
    pub spelled: CursorStep,
}

/// A local declared at the top level of the body with one initialiser and no
/// other write.
#[derive(Clone, Debug)]
pub struct Derived<'h> {
    pub local: LocalId,
    pub ty: HirType,
    pub at: usize,
    pub init: &'h HirExpr,
}

/// Cursors and derived locals of one loop body, excluding `induction`.
#[derive(Clone, Debug, Default)]
pub struct BodyLocals<'h> {
    pub cursors: Vec<Cursor>,
    pub derived: Vec<Derived<'h>>,
}

impl BodyLocals<'_> {
    /// The cursor named `local`.
    pub fn cursor(&self, local: LocalId) -> Option<&Cursor> {
        self.cursors.iter().find(|c| c.local == local)
    }

    /// The derived local named `local`.
    pub fn derived(&self, local: LocalId) -> Option<&Derived<'_>> {
        self.derived.iter().find(|d| d.local == local)
    }
}

/// Scan `body` (and the per-iteration `header` expressions of a `for`) for the
/// cursors and derived locals of the loop counted by `induction`.
pub fn scan<'h>(
    body: &'h HirBlock,
    header: &[&HirExpr],
    induction: LocalId,
    addr: &AddressTaken,
    ty_of: &dyn Fn(LocalId) -> Option<HirType>,
) -> BodyLocals<'h> {
    let mut out = BodyLocals::default();
    let scope = ScanScope {
        body,
        header,
        induction,
        addr,
    };
    let tail = body.result.as_deref();
    let positions = body
        .stmts
        .iter()
        .enumerate()
        .map(|(i, s)| (i, Some(s), None))
        .chain(tail.map(|t| (body.stmts.len(), None, Some(t))));
    for (at, stmt, tail) in positions {
        let expr = match (stmt.map(|s| &s.kind), tail) {
            (Some(HirStmtKind::Expression(e)), _) => Some(e),
            (Some(HirStmtKind::VariableDecl(d)), _) => {
                if let Some(init) = &d.init {
                    if d.local != induction
                        && !addr.locals.contains(&d.local)
                        && writes_in_block(d.local, body, header) == 1
                    {
                        out.derived.push(Derived {
                            local: d.local,
                            ty: d.ty.clone(),
                            at,
                            init,
                        });
                    }
                }
                d.init.as_ref()
            }
            (None, Some(t)) => Some(t),
            _ => None,
        };
        let Some(expr) = expr else {
            continue;
        };
        let steps = match whole_statement_step(expr) {
            Some(step) => vec![step],
            None => embedded_steps(expr),
        };
        for step in steps {
            let Some(ty) = ty_of(step.local) else {
                continue;
            };
            let cursor = Cursor {
                local: step.local,
                ty,
                step: step.step,
                at,
                spelled: step.spelled,
            };
            scope.push_if_sole(&mut out, cursor);
        }
    }
    out
}

/// The loop a scan runs over: where a candidate local is written and which
/// local is the counted induction.
struct ScanScope<'a> {
    body: &'a HirBlock,
    header: &'a [&'a HirExpr],
    induction: LocalId,
    addr: &'a AddressTaken,
}

impl ScanScope<'_> {
    /// File `cursor` when its local has this one write, is not the induction
    /// and has no address taken.
    fn push_if_sole(&self, out: &mut BodyLocals<'_>, cursor: Cursor) {
        if cursor.local != self.induction
            && writes_in_block(cursor.local, self.body, self.header) == 1
            && !self.addr.locals.contains(&cursor.local)
            && out.cursor(cursor.local).is_none()
        {
            out.cursors.push(cursor);
        }
    }
}

/// One increment found in a statement, before the local's type is read.
pub struct Step {
    /// The local the statement advances.
    pub local: LocalId,
    /// The signed amount added to the local on each execution.
    pub step: i128,
    /// How the statement spells the increment (`c++`, `c += k`, `c = c + k`).
    pub spelled: CursorStep,
}

/// `c = c + k` as the whole statement.
pub fn whole_statement_step(e: &HirExpr) -> Option<Step> {
    let target = match &e.kind {
        HirExprKind::Assign(a) => &a.target,
        HirExprKind::Compound(c) => &c.target,
        HirExprKind::IncDec(d) => &d.target,
        _ => return None,
    };
    let HirLValue::Local(local) = target else {
        return None;
    };
    let step = step_delta(e, *local)?;
    (step != 0).then_some(Step {
        local: *local,
        step,
        spelled: CursorStep::Statement,
    })
}

/// `c++` / `++c` nested in an expression that evaluates all of itself — never
/// under a short-circuit, a ternary, a match or a nested closure.
fn embedded_steps(e: &HirExpr) -> Vec<Step> {
    let mut finder = EmbeddedSteps {
        deferred: 0,
        found: Vec::new(),
    };
    finder.visit_expr(e);
    finder.found
}

struct EmbeddedSteps {
    deferred: u32,
    found: Vec<Step>,
}

impl HirVisit for EmbeddedSteps {
    fn visit_block(&mut self, _block: &HirBlock) {}

    fn visit_stmt(&mut self, _stmt: &HirStmt) {}

    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::IncDec(d) = &expr.kind {
            if let (HirLValue::Local(local), 0) = (&d.target, self.deferred) {
                let (step, spelled) = match d.op {
                    IncDecOp::PostInc => (1, CursorStep::PostInExpr),
                    IncDecOp::PostDec => (-1, CursorStep::PostInExpr),
                    IncDecOp::PreInc => (1, CursorStep::PreInExpr),
                    IncDecOp::PreDec => (-1, CursorStep::PreInExpr),
                };
                self.found.push(Step {
                    local: *local,
                    step,
                    spelled,
                });
            }
        }
        let defers = matches!(
            expr.kind,
            HirExprKind::LogicBinary(_)
                | HirExprKind::Ternary(_)
                | HirExprKind::Match(_)
                | HirExprKind::MatchType(_)
                | HirExprKind::NullCoalesce(_)
                | HirExprKind::SafeField(_)
                | HirExprKind::Block(_)
                | HirExprKind::Lambda(_)
                | HirExprKind::Closure(_)
                | HirExprKind::AsyncBlock(_)
                | HirExprKind::Spawn(_)
        );
        self.deferred += u32::from(defers);
        walk_hir_expr(self, expr);
        self.deferred -= u32::from(defers);
    }
}
