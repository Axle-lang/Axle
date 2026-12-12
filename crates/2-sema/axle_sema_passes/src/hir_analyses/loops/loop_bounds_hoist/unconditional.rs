//! Which accesses of a loop body run on **every** iteration — the premise a
//! precheck rests on.
//!
//! The precheck speaks about every index the group's formula reaches, where a
//! guard only spoke about the index actually formed. The two differ exactly
//! when some iteration skips the access, and a body indexing only under a
//! condition is that case:
//!
//! ```text
//! for (i of 0..n) { if (i < 3) { total = total + a[i]; } }   // a.length == 4
//! ```
//!
//! Nothing is out of bounds, and a precheck `n <= 4` would abort. Lifting a
//! trap that *would* have fired is the deal `loop_hoist_bound_traps.axle`
//! locks; inventing one is not. So a group's window is drawn from the accesses
//! this module returns, and a conditional access may only ride inside it.
//!
//! The premise is post-dominance of the body's entry, on the graph
//! [`axle_sema_facts::cfg::descent`] builds, with the kernel's [`PostDomTree`].
//! Each graph node carries the accesses its own statement evaluates, so nothing
//! is keyed back afterwards: an access is named by the address of its index
//! node, which is stable for as long as the pass does not rewrite the body.
//!
//! A body the descent refuses — one that can be left early — has no
//! unconditional access, and its loop keeps its guards.

use std::collections::HashSet;

use axle_common::word_access::{WordGuard, WordOp};
use axle_hir_core::tables::builtins;
use axle_hir_core::verdict::{BoundsCheckPolicy, HirLenSource};

use axle_hir::expr::{HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirLValue};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, walk_hir_lvalue, walk_hir_stmt, HirVisit};

use axle_sema_facts::cfg::descent::{descend, Descend, Part};
use axle_sema_kernel::graph::dominance::{BlockId, PostDomTree};

/// An access, named by the address of its index expression.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct AccessId(*const HirExpr);

/// The identity of the access whose index is `idx`: its address, compared and
/// hashed, never read through.
pub(super) fn access_id(idx: &HirExpr) -> AccessId {
    AccessId(idx)
}

/// The `Checked` accesses of `body` that run on every iteration of a loop
/// whose body it is, or `None` when the body can be left early — then no
/// statement of it, a nested loop included, runs on every iteration.
pub(super) fn unconditional_accesses(body: &HirBlock) -> Option<HashSet<AccessId>> {
    let cfg = descend(body, &mut PerNode)?;
    let Some(entry) = cfg.entry() else {
        return Some(HashSet::new());
    };
    let exits: Vec<BlockId> = cfg.exits().iter().map(|&e| BlockId(e as u32)).collect();
    let post = PostDomTree::from_preds(cfg.preds(), &exits);
    Some(
        cfg.nodes()
            .iter()
            .enumerate()
            .filter(|(node, _)| post.post_dominates(BlockId(*node as u32), entry))
            .flat_map(|(_, accesses)| accesses.iter().copied())
            .collect(),
    )
}

/// Hangs on each graph node the accesses of the statement it stands for.
struct PerNode;

impl Descend for PerNode {
    type Node = Vec<AccessId>;

    fn node(&mut self, part: Part<'_>) -> Self::Node {
        let mut own = OwnExprs {
            deferred: 0,
            found: Vec::new(),
        };
        match part {
            // `walk_hir_stmt` rather than `visit_stmt`, so the two no-op
            // overrides on `OwnExprs` stop the descent at this statement's own
            // expressions — its nested blocks and statements are other nodes.
            Part::Stmt(stmt) => walk_hir_stmt(&mut own, stmt),
            Part::Expr(e) | Part::Tail(e) => own.visit_expr(e),
            // A join, a loop guard's arm, a `try`'s implicit test: no source
            // expression stands here.
            Part::Synthetic => {}
        }
        own.found
    }

    /// A body that can be left early is refused whole.
    ///
    /// Post-dominance says "runs on every iteration that happens"; the precheck
    /// needs "the loop runs every iteration its header promises". A `return`
    /// breaks the second while leaving the first intact — in `for (i of 0..n)
    /// { return a[i]; }` the access is the body's only node and post-dominates
    /// the entry reflexively, yet one iteration runs.
    ///
    /// `break` and `continue` need no arm: descended alone the body has no
    /// enclosing loop, so the builder refuses their edge and the descent bails.
    fn admits(&mut self, stmt: &HirStmt) -> bool {
        !matches!(stmt.kind, HirStmtKind::Return(_) | HirStmtKind::Throw(_))
    }
}

/// A checked word read (`getU32BE(buf, i)`): its buffer, index, the length
/// sema stamped for it, and the bytes it spans.
pub(super) struct WordRead<'a> {
    pub(super) buffer: &'a HirExpr,
    pub(super) idx: &'a HirExpr,
    pub(super) len_source: HirLenSource,
    pub(super) bytes: u32,
}

/// `call` as a checked word read, or `None`. A word *store* is never one: it
/// writes the buffer, and the region scan refuses the loop before this is
/// asked.
pub(super) fn checked_word_read(call: &HirCallExpr) -> Option<WordRead<'_>> {
    let HirCallTarget::Builtin(id) = call.target else {
        return None;
    };
    let word = builtins::word_intrinsic(id)?.access;
    if word.op != WordOp::Get || word.guard != WordGuard::Checked {
        return None;
    }
    let [buffer, idx, len] = call.args.as_slice() else {
        return None;
    };
    let HirExprKind::ArrayLen(len) = &len.kind else {
        return None;
    };
    Some(WordRead {
        buffer,
        idx,
        len_source: len.len_source,
        bytes: word.width.bytes(),
    })
}

/// Whether `kind` may leave part of its subtree unevaluated. A wrong `false`
/// admits an access the precheck would trap for and the program would not.
///
/// `Await` defers too but already abandons the loop in `scan::BodyScan`. A
/// `Call` reaches here only to a stable callee, which always returns
/// (`stable_callees`), so it leaves nothing after it unevaluated.
///
/// A `Block` is here because post-dominance is computed over the loop body's
/// statements, not one nested in an expression.
pub(super) fn defers(kind: &HirExprKind) -> bool {
    matches!(
        kind,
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
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_)
            | HirExprKind::AwaitTimeout(_)
    )
}

/// Collects the `Checked` accesses **one** statement evaluates at its own graph
/// node, in an unconditionally evaluated position.
///
/// Nested statements and nested blocks are other nodes of the same graph and
/// are refused here rather than attributed to this one: an `if`'s node is its
/// condition, and reading its arms here would hand a branch's accesses the
/// condition's post-dominance.
struct OwnExprs {
    /// Depth inside expressions that may leave a subtree unevaluated. Zero is
    /// the only position an access is unconditional from.
    deferred: u32,
    found: Vec<AccessId>,
}

impl OwnExprs {
    fn note(&mut self, idx: &HirExpr, check: BoundsCheckPolicy) {
        if self.deferred == 0 && matches!(check, BoundsCheckPolicy::Checked) {
            self.found.push(access_id(idx));
        }
    }
}

impl HirVisit for OwnExprs {
    fn visit_block(&mut self, _block: &HirBlock) {}

    fn visit_stmt(&mut self, _stmt: &HirStmt) {}

    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::Index(i) => self.note(&i.idx, i.check.value),
            HirExprKind::Call(call) => {
                if let Some(word) = checked_word_read(call) {
                    self.note(word.idx, BoundsCheckPolicy::Checked);
                }
            }
            _ => {}
        }
        let defer = defers(&expr.kind);
        self.deferred += u32::from(defer);
        walk_hir_expr(self, expr);
        self.deferred -= u32::from(defer);
    }

    fn visit_lvalue(&mut self, lvalue: &HirLValue) {
        // An element store `arr[i] = v` is an access like any other.
        if let HirLValue::Index { idx, check, .. } = lvalue {
            self.note(idx, check.value);
        }
        walk_hir_lvalue(self, lvalue);
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId};
    use axle_hir_core::stamp::Stamped;
    use axle_hir_core::ty::{ArraySize, HirType};
    use axle_hir_core::verdict::{AccessBytes, IndexSignedness};

    use axle_hir::expr::HirIndexExpr;
    use axle_hir::stmt::{HirElse, HirIfStmt};

    use super::*;

    fn expr(ty: HirType, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, kind)
    }

    fn indexed() -> HirExpr {
        let array = expr(
            HirType::Array {
                elem: Box::new(HirType::I32),
                size: ArraySize::Dynamic,
            },
            HirExprKind::Local(LocalId::new(0)),
        );
        expr(
            HirType::I32,
            HirExprKind::Index(HirIndexExpr {
                receiver: Box::new(array),
                idx: Box::new(expr(HirType::I32, HirExprKind::Local(LocalId::new(1)))),
                idx_signedness: IndexSignedness::default(),
                check: Stamped::conservative(BoundsCheckPolicy::Checked),
                len_source: HirLenSource::Header,
                bytes: AccessBytes::default(),
            }),
        )
    }

    fn stmt(e: HirExpr) -> HirStmt {
        HirStmt::new(HirStmtKind::Expression(e), Span::dummy())
    }

    fn block(stmts: Vec<HirStmt>) -> HirBlock {
        HirBlock::new(stmts, Span::dummy())
    }

    #[test]
    fn test_unconditional_accesses_top_level_access_runs_every_iteration() {
        assert_eq!(
            unconditional_accesses(&block(vec![stmt(indexed())])).map(|u| u.len()),
            Some(1)
        );
    }

    /// `if (c) { arr[i]; }` forms no index on the paths where `c` is false.
    #[test]
    fn test_unconditional_accesses_access_under_a_branch_is_not_a_premise() {
        let body = block(vec![HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: expr(HirType::Bool, HirExprKind::BoolLiteral(true)),
                then_block: block(vec![stmt(indexed())]),
                else_arm: None,
            }),
            Span::dummy(),
        )]);
        assert_eq!(unconditional_accesses(&body).map(|u| u.len()), Some(0));
    }

    /// A body that can return early has no unconditional access at all.
    #[test]
    fn test_unconditional_accesses_body_with_return_is_refused() {
        let body = block(vec![
            stmt(indexed()),
            HirStmt::new(HirStmtKind::Return(None), Span::dummy()),
        ]);
        assert!(unconditional_accesses(&body).is_none());
    }

    /// The condition of an `if` is evaluated whichever arm runs, so an access in it
    /// is one every iteration makes.
    #[test]
    fn test_unconditional_accesses_access_in_an_if_condition_runs_every_iteration() {
        let body = block(vec![HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: indexed(),
                then_block: block(vec![]),
                else_arm: None,
            }),
            Span::dummy(),
        )]);
        assert_eq!(unconditional_accesses(&body).map(|u| u.len()), Some(1));
    }

    /// An access in each arm of an `if` is on one path or the other, never both.
    #[test]
    fn test_unconditional_accesses_access_in_both_arms_of_an_if_is_not_a_premise() {
        let body = block(vec![HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: expr(HirType::Bool, HirExprKind::BoolLiteral(true)),
                then_block: block(vec![stmt(indexed())]),
                else_arm: Some(HirElse::Block(block(vec![stmt(indexed())]))),
            }),
            Span::dummy(),
        )]);
        assert_eq!(unconditional_accesses(&body).map(|u| u.len()), Some(0));
    }
}
