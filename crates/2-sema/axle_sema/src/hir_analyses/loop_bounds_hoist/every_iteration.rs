//! Which `arr[i]` accesses run on **every** iteration — the premise the
//! preheader precheck rests on.
//!
//! The precheck is `n <= arr.length`, once, before the loop. It is *stronger*
//! than the guards it replaces: it speaks about every index in `[0, n)` where a
//! guard only spoke about the index actually reached. The two differ exactly
//! when some index in the range is never reached, and a body indexing only
//! under a condition is that case:
//!
//! ```text
//! for (i of 0..n) { if (i < 3) { total = total + a[i]; } }   // a.length == 4
//! ```
//!
//! Nothing is out of bounds — `i` never exceeds 2 at an access — and the
//! precheck `100 <= 4` aborts. Lifting a trap that *would* have fired is the
//! deal `loop_hoist_bound_traps.axle` locks; inventing one is not.
//!
//! The premise is post-dominance of the body's entry, on the graph
//! [`axle_hir_facts::cfg::descent`] builds, with the kernel's `PostDomTree`.
//! Each node carries the candidates of the statement it stands for, so nothing
//! is keyed back afterwards — `HirStmt` has no identity, and keying on the ids
//! of the expressions it contains would be one `HirNodeId(0)` away from
//! answering for a conditional access what was proven about its sibling.
//!
//! Every refusal yields an empty answer, which admits no candidate and leaves
//! the per-iteration guards standing.

use std::collections::HashMap;

use axle_hir::visitor::{walk_hir_expr, walk_hir_lvalue, walk_hir_stmt, HirVisit};
use axle_hir::{
    BoundsCheckPolicy, HirBlock, HirExpr, HirExprKind, HirLValue, HirLenSource, HirStmt,
    HirStmtKind, LocalId,
};

use axle_hir_facts::cfg::descent::{descend, Descend, Part};
use axle_sema_kernel::graph::dominance::{BlockId, PostDomTree};

use super::keys::{array_key, ArrayKey};
use super::scan::Candidate;

/// The arrays indexed by `induction` at an access that runs on every iteration,
/// each with a representative receiver for the precheck to be built from.
///
/// One entry per array, not per access: the precheck is per array, and any one
/// unconditional access to it is the whole premise.
pub(super) fn candidates(induction: LocalId, body: &HirBlock) -> HashMap<ArrayKey, Candidate> {
    let mut per_node = PerNode { induction };
    let Some(cfg) = descend(body, &mut per_node) else {
        return HashMap::new();
    };
    let Some(entry) = cfg.entry() else {
        return HashMap::new();
    };
    let exits: Vec<BlockId> = cfg.exits().iter().map(|&e| BlockId(e as u32)).collect();
    let post = PostDomTree::from_preds(cfg.preds(), &exits);

    let mut found: HashMap<ArrayKey, Candidate> = HashMap::new();
    for (node, payload) in cfg.nodes().iter().enumerate() {
        if !post.post_dominates(BlockId(node as u32), entry) {
            continue;
        }
        for (key, candidate) in payload {
            found.entry(*key).or_insert_with(|| candidate.clone());
        }
    }
    found
}

/// Hangs on each graph node the candidates of the statement it stands for.
struct PerNode {
    induction: LocalId,
}

impl PerNode {
    fn collect<F>(&self, fill: F) -> Vec<(ArrayKey, Candidate)>
    where
        F: FnOnce(&mut OwnExprs),
    {
        let mut own = OwnExprs {
            induction: self.induction,
            deferred: 0,
            found: Vec::new(),
        };
        fill(&mut own);
        own.found
    }
}

impl Descend for PerNode {
    type Node = Vec<(ArrayKey, Candidate)>;

    fn node(&mut self, part: Part<'_>) -> Self::Node {
        match part {
            // `walk_hir_stmt` rather than `visit_stmt`, so the two no-op
            // overrides on `OwnExprs` stop the descent at this statement's own
            // expressions — its nested blocks and statements are other nodes.
            Part::Stmt(stmt) => self.collect(|own| walk_hir_stmt(own, stmt)),
            Part::Expr(e) | Part::Tail(e) => self.collect(|own| own.visit_expr(e)),
            // A join, a loop guard's arm, a `try`'s implicit test: no source
            // expression stands here, so there is nothing to index.
            Part::Synthetic => Vec::new(),
        }
    }

    /// A body that can be left early is refused whole.
    ///
    /// Post-dominance says "runs on every iteration that happens"; the precheck
    /// needs "the loop reaches every index in `[0, n)`". A `return` breaks the
    /// second while leaving the first intact — in `for (i of 0..n) { return
    /// a[i]; }` the access is the body's only node and post-dominates the entry
    /// reflexively, yet one iteration runs.
    ///
    /// `break` and `continue` need no arm: descended alone the body has no
    /// enclosing loop, so the builder refuses their edge and the descent bails.
    fn admits(&mut self, stmt: &HirStmt) -> bool {
        !matches!(stmt.kind, HirStmtKind::Return(_) | HirStmtKind::Throw(_))
    }
}

/// One indexed access, as both the expression and the lvalue form present it.
///
/// A group rather than four positionals: `check` and `len_source` are both
/// small enums read off the same node, and the only thing separating them at a
/// call site is their order (CONV-014). Both call sites destructure the same
/// node, so grouping them costs nothing and removes the inversion.
struct Access<'a> {
    receiver: &'a HirExpr,
    idx: &'a HirExpr,
    check: BoundsCheckPolicy,
    len_source: HirLenSource,
}

/// Collects the `arr[induction]` accesses **one** statement evaluates at its own
/// graph node, in an unconditionally-evaluated position.
///
/// Nested statements and nested blocks are other nodes of the same graph and
/// are refused here rather than attributed to this one: an `if`'s node is its
/// condition, and reading its arms here would hand a branch's accesses the
/// condition's post-dominance.
struct OwnExprs {
    induction: LocalId,
    /// Depth inside expressions that may leave a subtree unevaluated. Zero is
    /// the only position an access is a candidate from.
    deferred: u32,
    found: Vec<(ArrayKey, Candidate)>,
}

impl OwnExprs {
    /// Record `arr[idx]` when `idx` is exactly the induction variable, the
    /// receiver is a bare array place, the guard is still `Checked` (an
    /// already-elided access needs no precheck), and the access names a length
    /// the precheck can read.
    ///
    /// The length-source gate is the precheck's own emission precondition
    /// (`mem::index::stamped_array_len`), asserted here rather than assumed.
    /// Without it the claim rests on [`array_key`] refusing a non-`Array`
    /// receiver, which agrees with "has a stamped length" only by coincidence —
    /// and the disagreement is a `HOISTED_PRECHECK_LENGTH_UNSTAMPED` internal
    /// error, the compiler refusing valid code.
    fn note_index(&mut self, access: Access<'_>) {
        let Access {
            receiver,
            idx,
            check,
            len_source,
        } = access;
        if self.deferred > 0 {
            return;
        }
        if !matches!(check, BoundsCheckPolicy::Checked) {
            return;
        }
        if matches!(len_source, HirLenSource::Unknown) {
            return;
        }
        if !matches!(&idx.kind, HirExprKind::Local(i) if *i == self.induction) {
            return;
        }
        if let Some(key) = array_key(receiver) {
            self.found.push((
                key,
                Candidate {
                    receiver: receiver.clone(),
                    len_source,
                },
            ));
        }
    }
}

impl HirVisit for OwnExprs {
    /// A nested block is a node of its own — see the type's doc.
    fn visit_block(&mut self, _block: &HirBlock) {}

    /// A nested statement is a node of its own — a `for`'s init and update, an
    /// `else if`. Same reason.
    fn visit_stmt(&mut self, _stmt: &HirStmt) {}

    fn visit_expr(&mut self, expr: &HirExpr) {
        // Answering `false` for a node that does defer admits an access the
        // precheck would trap for and the program would not. So this names the
        // deferring variants **that can still reach here**: the
        // short-circuiting operators, the arms of a choice, and the bodies that
        // run later or elsewhere.
        //
        // It is deliberately not the whole set. `Call` defers too — a callee
        // that throws leaves the rest of the expression unevaluated — and so do
        // `Await` and the concurrency family; every one of them is already a
        // *relocator* in `scan::BodyScan`, which abandons the loop outright
        // before any candidate here is read. Repeating them would suggest this
        // list is the gate, and it is the second half of one. The concurrency
        // variants below are named anyway, because they cost nothing and a
        // reader checking this list against `HirExprKind` should not have to
        // hold the other file in their head to see why they are absent.
        //
        // A `Block` is here for its own reason: its statements do run in order,
        // but the post-dominance above is computed over the statements of the
        // loop *body* and has nothing to say about one nested in an expression.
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
                | HirExprKind::CoroCreate(_)
                | HirExprKind::JoinCreate(_)
                | HirExprKind::AwaitTimeout(_)
        );
        if let HirExprKind::Index(i) = &expr.kind {
            self.note_index(Access {
                receiver: &i.receiver,
                idx: &i.idx,
                check: i.check,
                len_source: i.len_source,
            });
        }
        self.deferred += u32::from(defers);
        walk_hir_expr(self, expr);
        self.deferred -= u32::from(defers);
    }

    fn visit_lvalue(&mut self, lvalue: &HirLValue) {
        // An element store `arr[i] = v` is an access like any other: it is
        // guarded, so it is a candidate to elide and a premise to hoist on.
        if let HirLValue::Index {
            receiver,
            idx,
            check,
            len_source,
            idx_signedness: _,
            ..
        } = lvalue
        {
            self.note_index(Access {
                receiver,
                idx,
                check: *check,
                len_source: *len_source,
            });
        }
        walk_hir_lvalue(self, lvalue);
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{
        AccessBytes, ArraySize, HirAssignExpr, HirForLoopStmt, HirIfStmt, HirIndexExpr,
        HirLogicBinary, HirNodeId, HirType, IndexSignedness, LogicOp,
    };

    use super::*;

    const INDUCTION: u32 = 1;

    fn expr(ty: HirType, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, kind)
    }

    /// `arr` — a local of array type, so [`array_key`] admits it.
    fn array_local() -> HirExpr {
        expr(
            HirType::Array {
                elem: Box::new(HirType::I32),
                size: ArraySize::Dynamic,
            },
            HirExprKind::Local(LocalId::new(0)),
        )
    }

    fn induction() -> HirExpr {
        expr(HirType::I32, HirExprKind::Local(LocalId::new(INDUCTION)))
    }

    /// `arr[i]`, guarded, with a length the precheck could read.
    fn indexed() -> HirExpr {
        expr(
            HirType::I32,
            HirExprKind::Index(HirIndexExpr {
                receiver: Box::new(array_local()),
                idx: Box::new(induction()),
                idx_signedness: IndexSignedness::default(),
                check: BoundsCheckPolicy::Checked,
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

    fn found(body: &HirBlock) -> usize {
        candidates(LocalId::new(INDUCTION), body).len()
    }

    /// The shape every hoisted sample has: the access is a statement of the
    /// body, so it post-dominates the entry and the precheck may rest on it.
    #[test]
    fn test_candidates_top_level_access_runs_every_iteration() {
        assert_eq!(found(&block(vec![stmt(indexed())])), 1);
    }

    /// The miscompile this module exists for: `if (c) { arr[i]; }` forms no
    /// index on the paths where `c` is false, so a precheck against the loop
    /// bound would abort a program that never went out of bounds.
    #[test]
    fn test_candidates_access_under_a_branch_is_not_a_premise() {
        let body = block(vec![HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: expr(HirType::Bool, HirExprKind::BoolLiteral(true)),
                then_block: block(vec![stmt(indexed())]),
                else_arm: None,
            }),
            Span::dummy(),
        )]);
        assert_eq!(found(&body), 0);
    }

    /// A statement that *is* at the body's top level still fails the premise
    /// when a branch above it can leave the loop first — which is why the
    /// answer comes from post-dominance and not from nesting depth.
    #[test]
    fn test_candidates_access_after_a_returning_branch_is_not_a_premise() {
        let body = block(vec![
            HirStmt::new(
                HirStmtKind::If(HirIfStmt {
                    condition: expr(HirType::Bool, HirExprKind::BoolLiteral(true)),
                    then_block: block(vec![HirStmt::new(HirStmtKind::Return(None), Span::dummy())]),
                    else_arm: None,
                }),
                Span::dummy(),
            ),
            stmt(indexed()),
        ]);
        assert_eq!(found(&body), 0);
    }

    /// The condition of an `if` does run every iteration — but the right of a
    /// `&&` inside it does not, so the access is refused one level below the
    /// statement the graph proved.
    #[test]
    fn test_candidates_access_behind_a_short_circuit_is_not_a_premise() {
        let cond = expr(
            HirType::Bool,
            HirExprKind::LogicBinary(HirLogicBinary {
                op: LogicOp::And,
                lhs: Box::new(expr(HirType::Bool, HirExprKind::BoolLiteral(true))),
                rhs: Box::new(indexed()),
            }),
        );
        let body = block(vec![HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: cond,
                then_block: block(Vec::new()),
                else_arm: None,
            }),
            Span::dummy(),
        )]);
        assert_eq!(found(&body), 0);
    }

    /// The mirror of the short-circuit case: the *left* of a `&&` is evaluated
    /// on every execution of the condition, so it stays a premise. Without
    /// this, the barrier could be widened to "anything under a `&&`" and no
    /// test would notice the loss.
    #[test]
    fn test_candidates_access_left_of_a_short_circuit_stays_a_premise() {
        let cond = expr(
            HirType::Bool,
            HirExprKind::LogicBinary(HirLogicBinary {
                op: LogicOp::And,
                lhs: Box::new(expr(HirType::Bool, HirExprKind::BoolLiteral(true))),
                rhs: Box::new(expr(HirType::Bool, HirExprKind::BoolLiteral(true))),
            }),
        );
        let body = block(vec![
            stmt(indexed()),
            HirStmt::new(
                HirStmtKind::If(HirIfStmt {
                    condition: cond,
                    then_block: block(Vec::new()),
                    else_arm: None,
                }),
                Span::dummy(),
            ),
        ]);
        assert_eq!(found(&body), 1);
    }

    /// An element store is an access like any other — it is guarded, so it is
    /// both a guard to elide and a premise to hoist on.
    #[test]
    fn test_candidates_element_store_is_a_premise() {
        let store = expr(
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Index {
                    receiver: Box::new(array_local()),
                    idx: Box::new(induction()),
                    idx_signedness: IndexSignedness::default(),
                    check: BoundsCheckPolicy::Checked,
                    len_source: HirLenSource::Header,
                    bytes: AccessBytes::default(),
                },
                value: Box::new(expr(HirType::I32, HirExprKind::IntLiteral(7))),
            }),
        );
        assert_eq!(found(&block(vec![stmt(store)])), 1);
    }

    /// A `break` reaches out of the body it is descended from, so the graph
    /// cannot be built — and an unbuildable graph admits nothing rather than
    /// falling back to a shape nobody proved.
    #[test]
    fn test_candidates_unmodellable_body_admits_nothing() {
        let body = block(vec![
            stmt(indexed()),
            HirStmt::new(HirStmtKind::Break, Span::dummy()),
        ]);
        assert_eq!(found(&body), 0);
    }

    /// Post-dominance alone is not the premise. `for (i of 0..n) { return a[i]; }`
    /// has the access as the body's only node, so it post-dominates the entry
    /// reflexively — and the loop runs exactly once. A precheck against `n`
    /// would abort a program that only ever forms `a[0]`.
    #[test]
    fn test_candidates_a_body_that_returns_reaches_no_further_index() {
        let body = block(vec![HirStmt::new(
            HirStmtKind::Return(Some(indexed())),
            Span::dummy(),
        )]);
        assert_eq!(found(&body), 0);
    }

    /// The same for a `throw`: the loop is left, so the indices past this one
    /// are never formed.
    #[test]
    fn test_candidates_a_body_that_throws_reaches_no_further_index() {
        let body = block(vec![
            stmt(indexed()),
            HirStmt::new(
                HirStmtKind::Throw(axle_hir::HirThrowStmt {
                    value: expr(HirType::I32, HirExprKind::IntLiteral(0)),
                    thrown_class: None,
                    value_owned: false,
                }),
                Span::dummy(),
            ),
        ]);
        assert_eq!(found(&body), 0);
    }

    /// A C-style `for`'s update runs at the latch, not at the header. Its node
    /// does not post-dominate, and the header — which does — must not be handed
    /// the update's expressions: the loop below never evaluates its update, and
    /// a precheck resting on it would trap on an index nothing forms.
    #[test]
    fn test_candidates_a_for_update_is_not_the_headers_expression() {
        let inner = HirStmt::new(
            HirStmtKind::ForLoop(HirForLoopStmt {
                init: None,
                condition: Some(expr(HirType::Bool, HirExprKind::BoolLiteral(false))),
                update: Some(indexed()),
                body: block(Vec::new()),
                meta: Default::default(),
                bounds_prechecks: Vec::new(),
            }),
            Span::dummy(),
        );
        assert_eq!(found(&block(vec![inner])), 0);
    }
}
