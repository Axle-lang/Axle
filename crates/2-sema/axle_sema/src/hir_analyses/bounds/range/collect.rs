//! The two pre-passes that read a body once, before the interpretation runs,
//! and hand the context the facts it holds fixed for the whole function.
//!
//! Role: name the locals whose address escapes (they read ⊤), and build the
//! widening ladder the loop fixpoint snaps to instead of jumping to ∓∞.
//!
//! Entry invariant: the body is the one `interpret_function` is about to
//! interpret. Exit invariant: both collectors are conservative — a missed
//! poison entry is the only unsound direction and neither collector has one,
//! while a threshold only ever makes widening *tighter*, so a missed rung
//! costs precision and nothing else.

use std::collections::{HashMap, HashSet};

use axle_hir::visitor::{walk_hir_expr, HirVisit};
use axle_hir::{
    ArithOp, BitOp, FunctionId, HirBlock, HirCallTarget, HirExpr, HirExprKind, HirReturnBound,
    LocalId,
};

use axle_sema_kernel::interval::{Interval, NEG_INF, POS_INF};

/// The modulo-derived widening thresholds of `body`, largest first.
///
/// A `x % C` in the body says the value it produces has magnitude below `|C|`, and
/// the ladder already carries `|C| - 1` so the loop fixpoint stops there instead of
/// widening to ⊤. The summary producer reads the same ladder for a different
/// purpose: it needs *candidate premises*, and the modulus a body confines itself
/// by is the one interval worth assuming about its input.
pub(crate) fn modulus_ceilings(body: &HirBlock) -> Vec<i128> {
    let mut out: Vec<i128> = collect_widen_thresholds(body, &HashMap::new())
        .into_iter()
        .filter(|t| *t > 0)
        .collect();
    out.sort_unstable_by(|a, b| b.cmp(a));
    out
}

/// The set of locals whose address is taken anywhere in `body`. A `&local`
/// opens a store channel the value-blind analysis cannot track, so the
/// local is demoted to ⊤ for the whole function.
pub(super) fn collect_poisoned(body: &HirBlock) -> HashSet<LocalId> {
    let mut collector = PoisonCollector {
        poisoned: HashSet::new(),
    };
    collector.visit_block(body);
    collector.poisoned
}

struct PoisonCollector {
    poisoned: HashSet<LocalId>,
}

impl HirVisit for PoisonCollector {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::AddrOf(inner) = &expr.kind {
            if let HirExprKind::Local(id) = &inner.kind {
                self.poisoned.insert(*id);
            }
        }
        walk_hir_expr(self, expr);
    }
}

/// The loop-widening threshold ladder for `body`: for every `x % C` with a
/// literal `C`, the bounds `C-1` and `-(C-1)` a signed remainder cannot
/// exceed; for every `x & mask` with a literal non-negative `mask`, the bound
/// `mask`. These are the values a modulus / mask pins an assigned variable to
/// each iteration, so snapping the widening to them (rather than ∓∞) keeps the
/// bound alive through the fixpoint. Sound regardless of what is collected —
/// thresholds only make widening *tighter*, never wider.
pub(super) fn collect_widen_thresholds(
    body: &HirBlock,
    fn_returns: &HashMap<FunctionId, HirReturnBound>,
) -> Vec<i128> {
    let mut c = ThresholdCollector {
        thresholds: Vec::new(),
        fn_returns,
    };
    c.visit_block(body);
    c.thresholds.sort_unstable();
    c.thresholds.dedup();
    c.thresholds
}

struct ThresholdCollector<'a> {
    thresholds: Vec<i128>,
    /// The published return summaries, so a **callee's** confinement reaches this
    /// body's ladder.
    ///
    /// Without it a caller widens straight past the premise it had just
    /// established. `drive`'s `s = mix(s, …)` enters the loop inside `mix`'s
    /// premise, the call returns inside it, and the join is still inside it — but
    /// `drive`'s own body carries no modulus, so the widening has no rung to stop
    /// on and sends the bound to ⊤. The next round's argument then fails the
    /// premise, the summary is refused, and the fact is lost for good. The modulus
    /// that confines the value lives in the callee; the loop that carries it lives
    /// in the caller; the ladder has to span both.
    fn_returns: &'a HashMap<FunctionId, HirReturnBound>,
}

impl HirVisit for ThresholdCollector<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::ArithBinary(b)
                if matches!(b.op, ArithOp::Mod) && b.rhs.as_int_literal().is_some() =>
            {
                if let Some(c) = b.rhs.as_int_literal() {
                    let m = c.abs().saturating_sub(1);
                    self.thresholds.push(m);
                    self.thresholds.push(-m);
                }
            }
            // A summarised callee confines its result: stopping the widening at
            // that ceiling is what keeps the premise satisfiable across the
            // back edge.
            HirExprKind::Call(c) => {
                if let HirCallTarget::Function(fid) = &c.target {
                    if let Some(b) = self.fn_returns.get(fid) {
                        for iv in [b.premise, b.result] {
                            if let Interval::Range { lo, hi } = iv {
                                if hi < POS_INF {
                                    self.thresholds.push(hi);
                                }
                                if lo > NEG_INF {
                                    self.thresholds.push(lo);
                                }
                            }
                        }
                    }
                }
            }
            HirExprKind::BitBinary(b) if matches!(b.op, BitOp::And) => {
                for side in [&b.lhs, &b.rhs] {
                    if let Some(m) = side.as_int_literal() {
                        if m >= 0 {
                            self.thresholds.push(m);
                        }
                    }
                }
            }
            _ => {}
        }
        walk_hir_expr(self, expr);
    }
}
