//! The two pre-passes that read a body once, before the interpretation runs,
//! and hand the context the facts it holds fixed for the whole function.
//!
//! Role: name the locals whose address escapes (they read ⊤) and the parameters
//! the body writes (their entry seed no longer holds), and build the widening
//! ladder the loop fixpoint snaps to instead of jumping to ∓∞.
//!
//! Entry invariant: the body is the one `interpret_function` is about to
//! interpret. Exit invariant: every collector is conservative — a missed
//! poison or rewrite entry is the only unsound direction and neither collector
//! has one, while a threshold only ever makes widening *tighter*, so a missed
//! rung costs precision and nothing else.

use std::collections::HashSet;

use axle_hir_core::ids::{LocalId, ParamId};
use axle_hir_core::ops::{ArithOp, BitOp};
use axle_interval::{Interval, NEG_INF, POS_INF};

use axle_hir::expr::{CaptureMode, CaptureSource, HirExpr, HirExprKind, HirLValue};
use axle_hir::stmt::HirBlock;
use axle_hir::visitor::{walk_hir_expr, walk_hir_lvalue, HirVisit};

use super::callees::CalleeSummaries;

/// The modulo-derived widening thresholds of `body`, largest first.
///
/// A `x % C` in the body says the value it produces has magnitude below `|C|`, and
/// the ladder already carries `|C| - 1` so the loop fixpoint stops there instead of
/// widening to ⊤. The summary producer reads the same ladder for a different
/// purpose: it needs *candidate premises*, and the modulus a body confines itself
/// by is the one interval worth assuming about its input.
pub(crate) fn modulus_ceilings(body: &HirBlock) -> Vec<i128> {
    let mut out: Vec<i128> = collect_widen_thresholds(body, &CalleeSummaries::default())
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

/// The parameters `body` writes or whose address it takes.
///
/// A `Param` read answers the parameter's entry seed for the whole body, so a
/// write the interpreter does not track (`v = v - 4`) would leave every later
/// read at the interval the parameter held before it. Such a parameter reads ⊤
/// instead. Axle allows reassigning a parameter that is not declared `mut`, so
/// this is not a corner of the language.
pub(super) fn collect_rewritten_params(body: &HirBlock) -> HashSet<ParamId> {
    let mut collector = RewriteCollector {
        rewritten: HashSet::new(),
    };
    collector.visit_block(body);
    collector.rewritten
}

struct RewriteCollector {
    rewritten: HashSet<ParamId>,
}

impl HirVisit for RewriteCollector {
    fn visit_lvalue(&mut self, lvalue: &HirLValue) {
        if let HirLValue::Param(id) = lvalue {
            self.rewritten.insert(*id);
        }
        walk_hir_lvalue(self, lvalue);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::AddrOf(inner) = &expr.kind {
            if let HirExprKind::Param(id) = &inner.kind {
                self.rewritten.insert(*id);
            }
        } else if let HirExprKind::Closure(closure) = &expr.kind {
            let borrowed = closure
                .captures
                .iter()
                .filter_map(|c| match (c.source, c.mode) {
                    (CaptureSource::Param(id), CaptureMode::Borrow) => Some(id),
                    (
                        CaptureSource::Param(_),
                        CaptureMode::ByValueCopy | CaptureMode::ByValueMove,
                    )
                    | (CaptureSource::Local(_) | CaptureSource::SelfRecv, _) => None,
                });
            self.rewritten.extend(borrowed);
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
pub(super) fn collect_widen_thresholds(body: &HirBlock, callees: &CalleeSummaries) -> Vec<i128> {
    let mut c = ThresholdCollector {
        thresholds: Vec::new(),
        callees,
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
    callees: &'a CalleeSummaries,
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
                if let Some(b) = self.callees.summary_of(&c.target) {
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

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId};
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::{Capture, EnvTier, HirAssignExpr, HirClosure};
    use axle_hir::stmt::{HirStmt, HirStmtKind};

    use super::*;

    fn expr(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::FIRST, Span::dummy(), HirType::I32, kind)
    }

    fn body_of(e: HirExpr) -> HirBlock {
        HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(e), Span::dummy())],
            Span::dummy(),
        )
    }

    fn param(id: u32) -> HirExpr {
        expr(HirExprKind::Param(ParamId::new(id)))
    }

    #[test]
    fn test_collect_rewritten_params_assignment_to_a_param_is_collected() {
        let write = expr(HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Param(ParamId::new(1)),
            value: Box::new(expr(HirExprKind::IntLiteral(-5))),
        }));
        let rewritten = collect_rewritten_params(&body_of(write));
        assert_eq!(rewritten, HashSet::from([ParamId::new(1)]));
    }

    #[test]
    fn test_collect_rewritten_params_address_of_a_param_is_collected() {
        let taken = expr(HirExprKind::AddrOf(Box::new(param(2))));
        let rewritten = collect_rewritten_params(&body_of(taken));
        assert_eq!(rewritten, HashSet::from([ParamId::new(2)]));
    }

    #[test]
    fn test_collect_rewritten_params_read_only_param_is_not_collected() {
        let read = expr(HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Local(LocalId::new(0)),
            value: Box::new(param(0)),
        }));
        assert!(collect_rewritten_params(&body_of(read)).is_empty());
    }

    fn closure_capturing(mode: CaptureMode) -> HirExpr {
        expr(HirExprKind::Closure(HirClosure {
            fid: FunctionId::new(1),
            captures: vec![Capture {
                source: CaptureSource::Param(ParamId::new(3)),
                ty: HirType::I32,
                mode,
                refcount_on_capture: false,
                nullability: Default::default(),
            }],
            env_tier: EnvTier::Stack,
            escape: Default::default(),
        }))
    }

    #[test]
    fn test_collect_rewritten_params_borrowed_by_a_closure_is_collected() {
        let rewritten = collect_rewritten_params(&body_of(closure_capturing(CaptureMode::Borrow)));
        assert_eq!(rewritten, HashSet::from([ParamId::new(3)]));
    }

    #[test]
    fn test_collect_rewritten_params_copied_into_a_closure_is_not_collected() {
        let copied = closure_capturing(CaptureMode::ByValueCopy);
        assert!(collect_rewritten_params(&body_of(copied)).is_empty());
    }
}
