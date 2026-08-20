//! Body segmentation — split the (ref-rewritten) statement stream at
//! its await sites and assemble the `while(true) { if (__state == k)
//! … else if … }` dispatch machine.
//!
//! After `normalize` + `RefRewriter`, every suspension has the uniform
//! shape `frame.<slot> = await <fut>;` (an `Expression` statement whose
//! root is an `Assign` with an `Await` value). Each one splits the stream:
//!
//! ```text
//! arm k   : …prefix…; frame.__pend_j = <fut>; __state = k+1; return;
//! arm k+1 : frame.<slot> = await frame.__pend_j; …continuation…
//! ```
//!
//! An `if` whose branches contain awaits ends its arm: each branch
//! inlines up to its first suspension (or transitions straight to the
//! join state when it has none), branch continuations are their own arms
//! ending in a join transition, and the post-`if` statements become the
//! join arm. A transition is a bare `__state = j` store — the arm falls
//! out of the else-if chain and the `while(true)` re-dispatches.

use axle_common::abi::ASYNC_STATE_DONE;
use axle_diagnostics::Span;
use axle_hir::naming::ASYNC_STATE_FIELD_INDEX;
use axle_hir::NodeBuilder;
use axle_hir::{
    AwaitRuntime, CmpOp, HirAssignExpr, HirAwait, HirBlock, HirCmpBinary, HirExpr, HirExprKind,
    HirIfStmt, HirLValue, HirNodeId, HirProgram, HirStmt, HirStmtKind, HirType, HirUnaryExpr,
    HirWhileStmt, NodeIdAllocator, UnaryOp,
};
use axle_sema_kernel::graph::cfg::CfgGraph;

use crate::error::SemanticError;
use crate::hir_passes::async_lowering::extract::{
    return_none, stmt_contains_await, try_extract_suspension,
};
use crate::hir_passes::async_lowering::frame::FrameLayout;
use crate::hir_passes::async_lowering::rewrite::RefRewriter;
use crate::hir_passes::async_lowering::synth;

/// Build the machine body from the rewritten statement stream.
///
/// A frame-synthesis drift (a pend slot that cannot be appended, an
/// await handle that is neither `Future` nor `Task`, a state-transition
/// target arm left empty) is a compiler bug: it pushes a typed E0001
/// diagnostic into `errors` and takes a well-formed degenerate path, so
/// the program is rejected before codegen rather than aborting the
/// process or silently miscompiling.
pub(super) fn build_machine(
    program_span: Span,
    stmts: Vec<HirStmt>,
    layout: &mut FrameLayout,
    program: &mut HirProgram,
    ids: &mut NodeIdAllocator,
    errors: &mut Vec<SemanticError>,
) -> HirBlock {
    let span = synth(program_span);
    let mut b = Segmenter::new(layout, program, ids, span, errors);
    let last = b.lower_stmts(stmts, 0, Exit::FunctionEnd);
    // A void body may fall off its end — stamp DONE so the pump
    // terminates. Dead after a guaranteed return; DCE trims it.
    let done = b.rewriter().state_store(i128::from(ASYNC_STATE_DONE), span);
    b.arms[last].push(done);
    b.arms[last].push(return_none(span));

    let dispatch = b.into_dispatch();
    let while_stmt = HirStmt::new(
        HirStmtKind::While(HirWhileStmt {
            condition: HirExpr::new(
                ids.fresh(),
                span,
                HirType::Bool,
                HirExprKind::BoolLiteral(true),
            ),
            body: HirBlock::new(vec![dispatch], span),
            bounds_prechecks: Vec::new(),
            meta: Default::default(),
        }),
        span,
    );
    HirBlock::new(vec![while_stmt], span)
}

/// Where control goes when a statement stream runs off its end.
#[derive(Copy, Clone)]
enum Exit {
    /// The function body's end — the caller appends the DONE store.
    FunctionEnd,
    /// An `if` branch — transition to the join arm.
    Transition(usize),
}

struct Segmenter<'a> {
    layout: &'a mut FrameLayout,
    program: &'a mut HirProgram,
    ids: &'a mut NodeIdAllocator,
    arms: Vec<Vec<HirStmt>>,
    span: Span,
    /// The arm predecessor graph: `graph.preds()[k]` lists every arm a
    /// `__state = k` store transitions *from*. Node indices are index-paired
    /// with `arms` (both grow only through [`new_arm`](Self::new_arm)), so a
    /// non-empty `preds()[k]` is exactly "arm `k` is a real transition
    /// target" — what `into_dispatch`'s empty-arm skip must never drop.
    graph: CfgGraph<()>,
    /// Diagnostic sink for a frame-synthesis drift (see [`build_machine`]).
    errors: &'a mut Vec<SemanticError>,
}

impl NodeBuilder for Segmenter<'_> {
    fn node_ids(&mut self) -> &mut NodeIdAllocator {
        self.ids
    }
}

impl<'a> Segmenter<'a> {
    /// A fresh segmenter over arm 0 (the function's entry state), wired into
    /// the same predecessor graph the arm content vec grows in step with.
    fn new(
        layout: &'a mut FrameLayout,
        program: &'a mut HirProgram,
        ids: &'a mut NodeIdAllocator,
        span: Span,
        errors: &'a mut Vec<SemanticError>,
    ) -> Self {
        let mut graph = CfgGraph::new();
        graph
            .push((), &[])
            .expect("the entry node offers no predecessors, so it cannot be refused");
        Segmenter {
            layout,
            program,
            ids,
            arms: vec![Vec::new()],
            span,
            graph,
            errors,
        }
    }

    fn rewriter(&mut self) -> RefRewriter<'_> {
        RefRewriter {
            layout: self.layout,
            ids: self.ids,
            current_span: self.span,
        }
    }

    /// Mint a fresh, as-yet-unreachable arm: an empty statement vec paired
    /// with an empty-predecessor graph node at the same index. Its
    /// predecessor(s) are wired later, once the transition that reaches it is
    /// emitted, via [`record_edge`](Self::record_edge).
    fn new_arm(&mut self) -> usize {
        self.arms.push(Vec::new());
        self.graph
            .push((), &[])
            .expect("a node offering no predecessors has nothing the graph can refuse")
    }

    /// Wire `from → to` into the predecessor graph: a `__state = to` store
    /// was just emitted into arm `from`. `to` is always minted by an earlier
    /// `new_arm` before this is called, so the edge is well-formed by
    /// construction; a graph rejection is still surfaced as a diagnostic
    /// rather than `.expect()`-ed away — the same well-formed-degenerate
    /// posture every frame-synthesis drift in this pass takes (see
    /// [`build_machine`]).
    fn record_edge(&mut self, from: usize, to: usize) {
        if let Err(e) = self.graph.add_edge(from, to) {
            let span = self.span;
            self.errors
                .push(SemanticError::pass_schedule_invalid(&e.to_string(), span));
        }
    }

    /// Lower `stmts` starting in arm `cur`; returns the arm holding the
    /// stream's end. `exit` is consumed only by branch streams (the
    /// top-level caller appends its own terminator).
    fn lower_stmts(&mut self, stmts: Vec<HirStmt>, mut cur: usize, exit: Exit) -> usize {
        for stmt in stmts {
            match try_extract_suspension(stmt) {
                Ok((slot_assign, await_id, fut)) => {
                    cur = self.emit_suspension(cur, slot_assign, await_id, fut);
                }
                Err(stmt) if stmt_contains_await(&stmt) => {
                    cur = self.lower_compound(*stmt, cur);
                }
                Err(stmt) => self.arms[cur].push(*stmt),
            }
        }
        if let Exit::Transition(join) = exit {
            let span = self.span;
            let store = self.rewriter().state_store(join as i128, span);
            self.arms[cur].push(store);
            self.record_edge(cur, join);
        }
        cur
    }

    /// `frame.<slot> = await <fut>` → pend store + state store +
    /// suspend return in `cur`; the re-entry await lands in a fresh
    /// arm, which becomes the current one.
    ///
    /// `await_id` is the pre-segmentation `Await`'s own node id
    /// (`extract::try_extract_suspension`) — the key a stamped unwind
    /// cleanup may be filed under; re-keyed below onto the fresh re-entry
    /// `Await` codegen actually queries.
    fn emit_suspension(
        &mut self,
        cur: usize,
        slot_assign: Option<HirLValue>,
        await_id: HirNodeId,
        fut: HirExpr,
    ) -> usize {
        let span = self.span;
        let handle_ty = fut.ty.clone();
        // Append the pend slot before minting the re-entry arm. A `None`
        // is a frame-synthesis drift (`build_for` did not leave a Struct):
        // report it and leave `cur` unchanged so no partial suspension arm
        // is built — the program is rejected before codegen.
        let pend_idx = match self
            .layout
            .add_pend_slot(self.program, handle_ty.clone(), span)
        {
            Some(idx) => idx,
            None => {
                self.errors.push(SemanticError::pass_schedule_invalid(
                    "async_lowering: coroutine frame did not resolve to its synthesised struct",
                    span,
                ));
                return cur;
            }
        };
        let next = self.new_arm();

        // frame.__pend_j = <fut>;
        let pend_store = self.rewriter().field_store(pend_idx, fut, span);
        self.arms[cur].push(pend_store);
        let state_store = self.rewriter().state_store(next as i128, span);
        self.arms[cur].push(state_store);
        self.arms[cur].push(return_none(span));
        // Record `next` as a real transition target so `into_dispatch`'s
        // empty-arm skip reports it as a drift if it is ever dropped.
        self.record_edge(cur, next);

        // Re-entry guard: a machine whose dependency is still pending
        // yields right back (bare return, state untouched) so the loop can
        // advance other machines; the consume await runs only once done.
        let guard_read = self
            .rewriter()
            .field_read(pend_idx, handle_ty.clone(), span);
        let is_done = self.build_expr(
            span,
            HirType::Bool,
            HirExprKind::FutureIsDone(Box::new(guard_read)),
        );
        let not_done = self.build_expr(
            span,
            HirType::Bool,
            HirExprKind::Unary(HirUnaryExpr {
                op: UnaryOp::LogicalNot,
                operand: Box::new(is_done),
            }),
        );
        let guard = HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: not_done,
                then_block: HirBlock::new(vec![return_none(span)], span),
                else_arm: None,
            }),
            span,
        );
        self.arms[next].push(guard);

        // Re-entry: <slot> = await frame.__pend_j;
        let pend_read = self
            .rewriter()
            .field_read(pend_idx, handle_ty.clone(), span);
        // `handle_ty` is always `Future<T>` (Coro) or `Task<T>` (Thread),
        // since only a sema-typed `Await` reaches here. A different type is
        // a normaliser / type-checker drift: report it (E0001) and take a
        // well-formed `(Unit, Coro)` degenerate path, so the program is
        // rejected before codegen rather than miscompiling silently.
        let (result_ty, runtime) = match &handle_ty {
            HirType::Future(t) => ((**t).clone(), AwaitRuntime::Coro),
            HirType::Task(t) => ((**t).clone(), AwaitRuntime::Thread),
            _ => {
                self.errors.push(SemanticError::pass_schedule_invalid(
                    "async_lowering: await handle type is neither Future nor Task",
                    span,
                ));
                (HirType::Unit, AwaitRuntime::Coro)
            }
        };
        // The unwind-cleanup snapshot of the original `await` (already
        // rewritten onto frame fields by `rewrite::rewrite_unwind_cleanups`)
        // belongs to this re-entry node — the one codegen's post-call unwind
        // check reaches. The fresh node is built carrying it, and the
        // program-level entry is re-keyed to match; a re-entry that carried
        // nothing would leak every owned local live across the suspension.
        let cleanups = self.program.call_site_unwind_cleanups.remove(&await_id);
        let mut unwind = axle_hir::UnwindEdge::default();
        if let Some(stmts) = cleanups.as_ref() {
            unwind.set(stmts.clone());
        }
        let awaited = self.build_expr(
            span,
            result_ty,
            HirExprKind::Await(HirAwait {
                future: Box::new(pend_read),
                runtime,
                unwind,
            }),
        );
        if let Some(stmts) = cleanups {
            self.program
                .call_site_unwind_cleanups
                .insert(awaited.id, stmts);
        }
        let reentry = match slot_assign {
            Some(target) => HirStmt::new(
                HirStmtKind::Expression(self.build_expr(
                    span,
                    HirType::Unit,
                    HirExprKind::Assign(HirAssignExpr {
                        target,
                        value: Box::new(awaited),
                    }),
                )),
                span,
            ),
            None => HirStmt::new(HirStmtKind::Expression(awaited), span),
        };
        self.arms[next].push(reentry);
        next
    }

    /// An `if` / bare block whose interior suspends. Branch prefixes
    /// inline into `cur`; continuations become arms transitioning to
    /// a fresh join arm, which the caller continues in.
    fn lower_compound(&mut self, stmt: HirStmt, cur: usize) -> usize {
        match stmt.kind {
            HirStmtKind::If(ifs) => {
                let join = self.new_arm();
                let then_inline =
                    self.lower_branch(ifs.then_block.stmts, ifs.then_block.span, join);
                // Fold an `else if` into a synthetic else block so the
                // recursion handles arbitrary chains.
                let else_stmts = match ifs.else_arm {
                    Some(axle_hir::HirElse::Block(b)) => b.stmts,
                    Some(axle_hir::HirElse::ElseIf(else_if)) => vec![*else_if],
                    None => Vec::new(),
                };
                let else_inline = self.lower_branch(else_stmts, stmt.span, join);
                let rewritten = HirStmt::new(
                    HirStmtKind::If(HirIfStmt {
                        condition: ifs.condition,
                        then_block: then_inline,
                        else_arm: Some(axle_hir::HirElse::Block(else_inline)),
                    }),
                    stmt.span,
                );
                self.arms[cur].push(rewritten);
                join
            }
            // A bare scope block: post-drop-insertion its braces carry
            // no semantics (scope-exit cleanups are explicit
            // statements), so the statements flatten into the stream.
            HirStmtKind::Block(b) => self.lower_stmts(b.stmts, cur, Exit::FunctionEnd),
            // A compound that is neither If nor Block holds its await(s) in
            // value position (ternary branch, match arm, short-circuit
            // operand): `normalize` leaves those un-hoisted to preserve
            // evaluation order, and codegen lowers them inline. Keep the
            // statement verbatim — a valid inline suspension, not a drift.
            other => {
                self.arms[cur].push(HirStmt::new(other, stmt.span));
                cur
            }
        }
    }

    /// Lower one branch: returns the inline block for the `if` arm;
    /// the branch's tail (after its last suspension) transitions to
    /// `join`.
    fn lower_branch(&mut self, stmts: Vec<HirStmt>, span: Span, join: usize) -> HirBlock {
        // The branch inlines into a scratch arm whose statements move into
        // the if-branch block; continuation arms from inner suspensions
        // stay as real arms ending with the join transition.
        let scratch = self.new_arm();
        let _ = self.lower_stmts(stmts, scratch, Exit::Transition(join));
        let inline = std::mem::take(&mut self.arms[scratch]);
        HirBlock::new(inline, synth(span))
    }

    /// Assemble `if (__state == 0) {arm0} else if (__state == 1) …`.
    fn into_dispatch(mut self) -> HirStmt {
        let span = self.span;
        let mut chain: Option<HirStmt> = None;
        for k in (0..self.arms.len()).rev() {
            let body = std::mem::take(&mut self.arms[k]);
            if body.is_empty() {
                // Only scratch arms (drained into an inline block) are
                // legitimately empty; a transition target is always filled.
                // Checked for EVERY empty arm, including the highest-index
                // one the reversed walk visits first (`chain` still `None`)
                // — gating this behind `chain.is_some()` would leave that
                // arm's drop undetected. The `continue` below stays
                // conditioned on an existing chain, so the innermost arm
                // still falls through to the terminal `else { return }`.
                if !self.graph.preds()[k].is_empty() {
                    self.errors.push(SemanticError::pass_schedule_invalid(
                        "async_lowering: a state-transition target arm was left empty",
                        span,
                    ));
                }
                if chain.is_some() {
                    continue;
                }
            }
            let cond = self.state_eq(k as i128, span);
            let else_arm = match chain.take() {
                Some(s) => Some(axle_hir::HirElse::ElseIf(Box::new(s))),
                // Innermost arm: `__state` is always one of the enumerated
                // indices, so terminate with a neutral `return` rather than
                // fall through to the `while(true)` header — a dead back-edge
                // LLVM could not otherwise prove terminates.
                None => Some(axle_hir::HirElse::Block(HirBlock::new(
                    vec![return_none(span)],
                    span,
                ))),
            };
            let if_stmt = HirStmt::new(
                HirStmtKind::If(HirIfStmt {
                    condition: cond,
                    then_block: HirBlock::new(body, span),
                    else_arm,
                }),
                span,
            );
            chain = Some(if_stmt);
        }
        // The last arm always carries the seeded DONE-store + `Return`, so
        // the fallback is unreachable on a well-formed machine — a neutral
        // `return;` guard-rail, not a panic, if a refactor empties every arm.
        chain.unwrap_or_else(|| return_none(span))
    }

    /// `frame.__state == k`
    fn state_eq(&mut self, k: i128, span: Span) -> HirExpr {
        let state = self
            .rewriter()
            .field_read(ASYNC_STATE_FIELD_INDEX, HirType::I64, span);
        let lit = self.build_expr(span, HirType::I64, HirExprKind::IntLiteral(k));
        self.build_expr(
            span,
            HirType::Bool,
            HirExprKind::CmpBinary(HirCmpBinary {
                signedness: axle_hir::ScalarSignedness::default(),
                op: CmpOp::Eq,
                lhs: Box::new(state),
                rhs: Box::new(lit),
                unified_ty: HirType::I64,
            }),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hir_passes::async_lowering::frame;
    use axle_hir::{
        AwaitRuntime, FunctionId, HirAssignExpr, HirAwait, HirCallExpr, HirCallTarget, HirElse,
        HirFunction, HirNodeId, LocalId,
    };

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn node() -> HirNodeId {
        HirNodeId::new(0)
    }

    /// A bare `async fn f(): i32 {}` — no params, no locals — just enough
    /// scaffolding for `frame::build_for` to mint a frame `TypeId` the
    /// segmenter appends pend slots onto.
    fn bare_async_program() -> HirProgram {
        let mut p = HirProgram::new();
        p.push_function(HirFunction {
            id: FunctionId::new(0),
            name: "f".to_string(),
            is_async: true,
            return_type: HirType::I32,
            body: HirBlock::new(Vec::new(), sp()),
            span: sp(),
            ..Default::default()
        });
        p
    }

    fn future_call(fid: u32) -> HirExpr {
        HirExpr::new(
            node(),
            sp(),
            HirType::Future(Box::new(HirType::I32)),
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(fid)),
                args: Vec::new(),
                callee_span: sp(),
                effect: Default::default(),
            }),
        )
    }

    /// `l<local> = await g();` — the uniform suspension shape the segmenter
    /// splits at.
    fn await_stmt(local: u32, fid: u32) -> HirStmt {
        let awaited = HirExpr::new(
            node(),
            sp(),
            HirType::I32,
            HirExprKind::Await(HirAwait {
                future: Box::new(future_call(fid)),
                runtime: AwaitRuntime::Coro,
                unwind: Default::default(),
            }),
        );
        HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                node(),
                sp(),
                HirType::Unit,
                HirExprKind::Assign(HirAssignExpr {
                    target: HirLValue::Local(LocalId::new(local)),
                    value: Box::new(awaited),
                }),
            )),
            sp(),
        )
    }

    /// Two sequential awaits lower into a straight-line waterfall: arm 0 →
    /// arm 1 → arm 2, one predecessor edge per suspension, mirrored by the
    /// inverted successor view.
    #[test]
    fn test_lower_stmts_two_sequential_awaits_wires_waterfall_predecessors() {
        let mut program = bare_async_program();
        let mut layout = frame::build_for(&mut program, 0, sp());
        let mut ids = NodeIdAllocator::new(0);
        let mut errors = Vec::new();
        let mut seg = Segmenter::new(&mut layout, &mut program, &mut ids, sp(), &mut errors);

        let stmts = vec![await_stmt(0, 1), await_stmt(0, 1)];
        let last = seg.lower_stmts(stmts, 0, Exit::FunctionEnd);

        assert_eq!(last, 2, "two suspensions mint two fresh re-entry arms");
        assert_eq!(
            seg.graph.preds(),
            &[vec![], vec![0], vec![1]],
            "each suspension wires exactly one predecessor edge, in sequence"
        );
        let succ = seg.graph.succ();
        assert_eq!(succ[0], vec![1], "arm 0 falls through to its re-entry arm");
        assert_eq!(succ[1], vec![2], "arm 1 falls through to its re-entry arm");
        assert!(
            errors.is_empty(),
            "a well-formed waterfall reports no drift: {errors:?}"
        );
    }

    /// An `if` whose then-branch awaits and whose else-branch does not: both
    /// branch continuations transition into the same join arm — the branch
    /// merge shape `CfgGraph::succ` documents (`{then, else} → merge`), here
    /// with the then-side continuation one hop further out because of its
    /// suspension. Filling the join arm afterward (as the real caller would,
    /// continuing the statement stream past the `if`) converges cleanly.
    #[test]
    fn test_lower_compound_if_wires_both_branches_into_join_and_converges() {
        let mut program = bare_async_program();
        let mut layout = frame::build_for(&mut program, 0, sp());
        let mut ids = NodeIdAllocator::new(0);
        let mut errors = Vec::new();
        let mut seg = Segmenter::new(&mut layout, &mut program, &mut ids, sp(), &mut errors);

        let cond = HirExpr::new(node(), sp(), HirType::Bool, HirExprKind::BoolLiteral(true));
        let if_stmt = HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: cond,
                then_block: HirBlock::new(vec![await_stmt(0, 1)], sp()),
                else_arm: Some(HirElse::Block(HirBlock::new(Vec::new(), sp()))),
            }),
            sp(),
        );

        let join = seg.lower_compound(if_stmt, 0);
        assert_eq!(join, 1, "join is minted first, right after the entry arm");

        // then-scratch (2) and else-scratch (4) are drained into their inline
        // blocks and carry no predecessor edge (nothing transitions into a
        // branch's own scratch arm); the post-await continuation (3) has
        // exactly the scratch it suspended from as its predecessor; the join
        // (1) has both branch continuations as predecessors.
        assert_eq!(seg.graph.preds()[2], Vec::<usize>::new(), "then-scratch");
        assert_eq!(seg.graph.preds()[4], Vec::<usize>::new(), "else-scratch");
        assert_eq!(seg.graph.preds()[3], vec![2], "post-await continuation");
        assert_eq!(
            seg.graph.preds()[1],
            vec![3, 4],
            "join sees both branch continuations"
        );

        // The caller continues lowering past the `if` into the join arm —
        // exactly what makes arm 1's content non-empty despite being a
        // transition target.
        seg.arms[0].push(return_none(sp()));
        seg.arms[join].push(return_none(sp()));
        let _ = seg.into_dispatch();
        assert!(
            errors.is_empty(),
            "every transition target is filled: no drift reported: {errors:?}"
        );
    }

    /// The former livelock hazard: a `__state = k` transition target the
    /// statement stream never continues into. Before the debug_assert →
    /// diagnostic hardening this arm silently vanished from the dispatch
    /// chain in release builds (`into_dispatch`'s empty-arm skip has no way
    /// to tell a legitimate scratch arm from a dropped reachable state), and
    /// the runtime pump would loop forever re-entering a state with no arm.
    /// `into_dispatch` now reports it as a typed E0001 instead of silently
    /// dropping it — the compiler rejects the program rather than shipping a
    /// binary that hangs.
    #[test]
    fn test_into_dispatch_reports_drift_when_a_targeted_arm_is_left_empty() {
        let mut program = bare_async_program();
        let mut layout = frame::build_for(&mut program, 0, sp());
        let mut ids = NodeIdAllocator::new(0);
        let mut errors = Vec::new();
        let mut seg = Segmenter::new(&mut layout, &mut program, &mut ids, sp(), &mut errors);

        let cond = HirExpr::new(node(), sp(), HirType::Bool, HirExprKind::BoolLiteral(true));
        let if_stmt = HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: cond,
                then_block: HirBlock::new(vec![await_stmt(0, 1)], sp()),
                else_arm: Some(HirElse::Block(HirBlock::new(Vec::new(), sp()))),
            }),
            sp(),
        );
        seg.lower_compound(if_stmt, 0);
        seg.arms[0].push(return_none(sp()));
        // The join arm (1) is never filled — the drift `into_dispatch` must
        // catch instead of silently dropping the `__state == 1` case.

        let dispatch = seg.into_dispatch();
        assert!(
            matches!(dispatch.kind, HirStmtKind::If(_)),
            "still produces a well-formed dispatch chain, not a panic or a hang"
        );
        assert_eq!(
            errors.len(),
            1,
            "the empty targeted join arm is reported exactly once: {errors:?}"
        );
        assert_eq!(errors[0].code, crate::error::ErrorCode::E0001);
        assert!(errors[0].message.contains("left empty"));
    }

    /// The blind spot the `&& chain.is_some()` guard hid: when the empty
    /// *targeted* arm is the highest-index one, the reversed dispatch walk
    /// visits it first with `chain` still `None`, so the old guard's
    /// short-circuit skipped its predecessor check and the reachable
    /// `__state == k` was dropped with no diagnostic. The check must fire on
    /// the highest arm too — this mints arm 1 as a real transition target
    /// (`preds = [0]`) but leaves it empty, with arm 0 carrying the
    /// terminator, and asserts the drift is still reported exactly once.
    #[test]
    fn test_into_dispatch_reports_drift_when_the_highest_arm_is_left_empty() {
        let mut program = bare_async_program();
        let mut layout = frame::build_for(&mut program, 0, sp());
        let mut ids = NodeIdAllocator::new(0);
        let mut errors = Vec::new();
        let mut seg = Segmenter::new(&mut layout, &mut program, &mut ids, sp(), &mut errors);

        let arm1 = seg.new_arm();
        seg.record_edge(0, arm1);
        seg.arms[0].push(return_none(sp()));
        // arm1 is the highest index and a real transition target, but is left
        // empty — the case the reversed walk hits first, `chain == None`.

        let _dispatch = seg.into_dispatch();
        assert_eq!(
            errors.len(),
            1,
            "the empty highest-index target arm is reported exactly once: {errors:?}"
        );
        assert_eq!(errors[0].code, crate::error::ErrorCode::E0001);
        assert!(errors[0].message.contains("left empty"));
    }

    /// `CfgGraph::add_edge` rejects a target index it never saw pushed
    /// (`CfgError::EdgeNodeOutOfRange`); `record_edge` surfaces that as a
    /// diagnostic rather than propagating a panic, so a segmenter bug that
    /// somehow named an unminted arm is a reported compiler bug, not an ICE.
    #[test]
    fn test_record_edge_reports_out_of_range_target_instead_of_panicking() {
        let mut program = bare_async_program();
        let mut layout = frame::build_for(&mut program, 0, sp());
        let mut ids = NodeIdAllocator::new(0);
        let mut errors = Vec::new();
        let mut seg = Segmenter::new(&mut layout, &mut program, &mut ids, sp(), &mut errors);

        seg.record_edge(0, 7);

        assert_eq!(
            errors.len(),
            1,
            "an out-of-range edge is reported: {errors:?}"
        );
        assert_eq!(errors[0].code, crate::error::ErrorCode::E0001);
    }

    /// `emit_suspension` must re-key a `call_site_unwind_cleanups` snapshot
    /// from the pre-segmentation `await`'s node id onto the freshly minted
    /// re-entry `Await` — the node codegen's post-call unwind check
    /// actually queries once the machine is built. `await_stmt` builds its
    /// inner `Await` at `node()` (`HirNodeId::new(0)`), so a stamp planted
    /// under that key must be GONE afterward, re-keyed onto whatever fresh
    /// id the re-entry `Await` got — never left orphaned under the old key
    /// (which would silently drop the cleanup) and never duplicated under
    /// both (which would double-free were codegen ever to consult the old
    /// key by accident). Locks the re-keying half of the "owned local
    /// across a suspension leaks on every path" fix.
    #[test]
    fn test_emit_suspension_rekeys_unwind_cleanup_onto_the_reentry_await() {
        let mut program = bare_async_program();
        let mut layout = frame::build_for(&mut program, 0, sp());
        let mut ids = NodeIdAllocator::new(0);
        let mut errors = Vec::new();

        let stale_key = HirNodeId::new(0);
        program
            .call_site_unwind_cleanups
            .insert(stale_key, vec![HirStmt::new(HirStmtKind::Break, sp())]);

        let mut seg = Segmenter::new(&mut layout, &mut program, &mut ids, sp(), &mut errors);
        let stmts = vec![await_stmt(0, 1)];
        let _ = seg.lower_stmts(stmts, 0, Exit::FunctionEnd);

        assert!(
            !program.call_site_unwind_cleanups.contains_key(&stale_key),
            "the pre-segmentation await's stamp must not survive under the old key"
        );
        assert_eq!(
            program.call_site_unwind_cleanups.len(),
            1,
            "exactly one entry survives, re-keyed onto the re-entry Await — \
             neither dropped nor duplicated"
        );
    }

    /// The freshly minted re-entry `Await` must CARRY the same cleanup list the
    /// re-keyed table entry holds for it. The node is built from scratch, so
    /// its edge starts unstamped; leaving it that way would make a reader of
    /// the node replay nothing and leak every owned local live across the
    /// suspension, while the table still claimed otherwise.
    #[test]
    fn test_emit_suspension_reentry_await_carries_the_rekeyed_cleanups() {
        let mut program = bare_async_program();
        let mut layout = frame::build_for(&mut program, 0, sp());
        let mut ids = NodeIdAllocator::new(0);
        let mut errors = Vec::new();

        program.call_site_unwind_cleanups.insert(
            HirNodeId::new(0),
            vec![HirStmt::new(HirStmtKind::Break, sp())],
        );

        let mut seg = Segmenter::new(&mut layout, &mut program, &mut ids, sp(), &mut errors);
        let _ = seg.lower_stmts(vec![await_stmt(0, 1)], 0, Exit::FunctionEnd);
        // `(node id, carried cleanup count)` of every `Await` the machine
        // holds, taken while the segmenter still owns the arms.
        let carried: Vec<(HirNodeId, usize)> = seg
            .arms
            .iter()
            .flatten()
            .filter_map(await_in_stmt)
            .collect();
        drop(seg);

        assert_eq!(carried.len(), 1, "one re-entry await: {carried:?}");
        let (id, len) = carried[0];
        assert_eq!(
            program.call_site_unwind_cleanups.get(&id).map(Vec::len),
            Some(len),
            "the node's list and the table's entry must be the same list"
        );
        assert_eq!(len, 1, "the planted cleanup survives onto the node");
    }

    /// The `(id, cleanup count)` of the `Await` inside a re-entry statement —
    /// bare (`await f;`) or through the slot assignment (`x = await f;`).
    fn await_in_stmt(stmt: &HirStmt) -> Option<(HirNodeId, usize)> {
        let HirStmtKind::Expression(e) = &stmt.kind else {
            return None;
        };
        let inner = match &e.kind {
            HirExprKind::Assign(a) => a.value.as_ref(),
            _ => e,
        };
        let HirExprKind::Await(aw) = &inner.kind else {
            return None;
        };
        Some((inner.id, aw.unwind.cleanups().len()))
    }
}
