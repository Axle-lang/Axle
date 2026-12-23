//! Body segmentation — split the (ref-rewritten) statement stream at
//! its await sites and assemble the `while(true) { if (__state == k)
//! … else if … }` dispatch machine.
//!
//! After `normalize` + [`RefRewriter`], every suspension has the uniform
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
//! join arm. A loop is cut the same way ([`loops`]), and so is the body of a
//! `try` ([`protected`]). A transition is a bare `__state = j` store — the arm falls
//! out of the else-if chain and the `while(true)` re-dispatches.

mod dispatch;
mod loops;
mod protected;

use std::mem;

use axle_common::abi::MACHINE_STATE_DONE;
use axle_diagnostics::Span;
use axle_hir_core::ops::UnaryOp;
use axle_hir_core::ty::HirType;

use axle_hir::build::NodeBuilder;
use axle_hir::expr::{
    HirAssignExpr, HirAwait, HirExpr, HirExprKind, HirLValue, HirUnaryExpr, UnwindEdge,
};
use axle_hir::program::{HirProgram, NodeIdAllocator};
use axle_hir::stmt::{HirBlock, HirElse, HirIfStmt, HirStmt, HirStmtKind, HirWhileStmt};

use axle_sema_kernel::graph::cfg::CfgGraph;

use crate::error::SemanticError;
use crate::hir_passes::concurrency::machine_lowering::extract::{
    return_none, stmt_contains_await, try_extract_suspension,
};
use crate::hir_passes::concurrency::machine_lowering::frame::FrameLayout;
use crate::hir_passes::concurrency::machine_lowering::rewrite::RefRewriter;
use crate::hir_passes::concurrency::machine_lowering::{synth, PASS_NAME};

use protected::ProtectedArms;

/// Build the machine from the rewritten statement stream.
///
/// A frame-synthesis drift (a pend slot that cannot be appended, an
/// await handle that is not a `Future<T>`, a state-transition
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
    let last = b.lower_stmts(stmts, 0, Exit::Fallthrough);
    // A void body may fall off its end — stamp DONE so the pump
    // terminates. Dead after a guaranteed return; DCE trims it.
    let done = b
        .rewriter()
        .state_store(i128::from(MACHINE_STATE_DONE), span);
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
    /// No store: the stream runs on into what follows it, the body's end or the
    /// statements after a bare block.
    Fallthrough,
    /// An `if` branch or a loop's turn — transition to the join or header arm.
    Transition(usize),
}

struct Segmenter<'a> {
    layout: &'a mut FrameLayout,
    program: &'a mut HirProgram,
    ids: &'a mut NodeIdAllocator,
    arms: Vec<Vec<HirStmt>>,
    /// The `try`s cut so far, an inner one ahead of the one around it.
    protected: Vec<ProtectedArms>,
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
            protected: Vec::new(),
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

    /// Report a frame-synthesis drift (see [`build_machine`]) as an E0001
    /// diagnostic at the span of the function being lowered.
    fn report_drift(&mut self, detail: &str) {
        let span = self.span;
        self.errors.push(SemanticError::lowering_invariant_broken(
            PASS_NAME, detail, span,
        ));
    }

    /// Wire `from → to` into the predecessor graph: a `__state = to` store
    /// was just emitted into arm `from`.
    ///
    /// `to` is always minted by an earlier [`new_arm`](Self::new_arm) before
    /// this is called, so the edge is well-formed by construction; a graph
    /// rejection is still surfaced as a diagnostic rather than `.expect()`-ed
    /// away — the same well-formed-degenerate posture every frame-synthesis
    /// drift in this pass takes.
    fn record_edge(&mut self, from: usize, to: usize) {
        if let Err(e) = self.graph.add_edge(from, to) {
            self.report_drift(&e.to_string());
        }
    }

    /// Lower `stmts` starting in arm `cur`; returns the arm holding the
    /// stream's end. `exit` is consumed only by branch streams (the
    /// top-level caller appends its own terminator).
    fn lower_stmts(&mut self, stmts: Vec<HirStmt>, mut cur: usize, exit: Exit) -> usize {
        for stmt in stmts {
            match try_extract_suspension(stmt) {
                Ok((slot_assign, unwind, fut)) => {
                    cur = self.emit_suspension(cur, slot_assign, unwind, fut);
                }
                Err(stmt) if stmt_contains_await(&stmt) => {
                    cur = self.lower_compound(*stmt, cur);
                }
                Err(stmt) => self.arms[cur].push(*stmt),
            }
        }
        if let Exit::Transition(next) = exit {
            self.go_to(cur, next);
        }
        cur
    }

    /// `frame.<slot> = await <fut>` → pend store + state store +
    /// suspend return in `cur`; the re-entry await lands in a fresh
    /// arm, which becomes the current one.
    ///
    /// `unwind` is the pre-segmentation `Await`'s own edge
    /// (`extract::try_extract_suspension`) — the re-entry `Await` codegen
    /// actually queries is a fresh node, so it must be built carrying that
    /// edge; a re-entry built bare would replay nothing on its unwind path.
    fn emit_suspension(
        &mut self,
        cur: usize,
        slot_assign: Option<HirLValue>,
        unwind: UnwindEdge,
        fut: HirExpr,
    ) -> usize {
        let span = self.span;
        let handle_ty = fut.ty.clone();

        // Append the pend slot before minting the re-entry arm. A `None`
        // is a frame-synthesis drift (`build_for` did not leave a Struct):
        // report it and leave `cur` unchanged so no partial suspension arm
        // is built — the program is rejected before codegen.
        let Some(pend_idx) = self
            .layout
            .add_pend_slot(self.program, handle_ty.clone(), span)
        else {
            self.report_drift("the coroutine frame did not resolve to its synthesised struct");
            return cur;
        };
        let next = self.new_arm();
        self.suspend(cur, next, pend_idx, fut);
        let guard = self.reentry_guard(pend_idx, handle_ty.clone());
        self.arms[next].push(guard);
        let reentry = self.reentry(pend_idx, handle_ty, slot_assign, unwind);
        self.arms[next].push(reentry);
        next
    }

    /// End arm `cur` on the wait: file the handle in its pend slot, move the
    /// state to `next` and return.
    fn suspend(&mut self, cur: usize, next: usize, pend_idx: u32, fut: HirExpr) {
        let span = self.span;
        // frame.__pend_j = <fut>;
        let pend_store = self.rewriter().field_store(pend_idx, fut, span);
        self.arms[cur].push(pend_store);
        let state_store = self.rewriter().state_store(next as i128, span);
        self.arms[cur].push(state_store);
        self.arms[cur].push(return_none(span));

        // Record `next` as a real transition target so `into_dispatch`'s
        // empty-arm skip reports it as a drift if it is ever dropped.
        self.record_edge(cur, next);
    }

    /// A machine whose dependency is still pending yields right back (bare
    /// return, state untouched) so the loop can advance other machines; the
    /// consume await runs only once done.
    fn reentry_guard(&mut self, pend_idx: u32, handle_ty: HirType) -> HirStmt {
        let span = self.span;
        let guard_read = self.rewriter().field_read(pend_idx, handle_ty, span);
        let is_done = self.build_expr(
            span,
            HirType::Bool,
            HirExprKind::HandleIsDone(Box::new(guard_read)),
        );
        let not_done = self.build_expr(
            span,
            HirType::Bool,
            HirExprKind::Unary(HirUnaryExpr {
                exactness: Default::default(),
                op: UnaryOp::LogicalNot,
                operand: Box::new(is_done),
            }),
        );
        HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: not_done,
                then_block: HirBlock::new(vec![return_none(span)], span),
                else_arm: None,
            }),
            span,
        )
    }

    /// `<slot> = await frame.__pend_j;`
    fn reentry(
        &mut self,
        pend_idx: u32,
        handle_ty: HirType,
        slot_assign: Option<HirLValue>,
        unwind: UnwindEdge,
    ) -> HirStmt {
        let span = self.span;
        let pend_read = self
            .rewriter()
            .field_read(pend_idx, handle_ty.clone(), span);

        // Only a sema-typed `Await` reaches here; any other type is a drift,
        // reported (E0001) on a well-formed `Unit` path rather than miscompiled.
        let result_ty = match handle_ty.future_value() {
            Some(value) => value.clone(),
            None => {
                self.report_drift("an awaited handle is not typed Future<T>");
                HirType::Unit
            }
        };

        // The unwind-cleanup list the original `await` carried (already
        // rewritten onto frame fields by `RefRewriter`) belongs to this re-entry
        // node — the one codegen's post-call unwind check reaches. A re-entry
        // carrying nothing would leak every owned local live across the
        // suspension.
        let awaited = self.build_expr(
            span,
            result_ty,
            HirExprKind::Await(HirAwait {
                future: Box::new(pend_read),
                unwind,
            }),
        );
        match slot_assign {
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
        }
    }

    /// An `if`, a loop, a `try` or a bare block whose interior suspends. Branch prefixes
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
                    Some(HirElse::Block(b)) => b.stmts,
                    Some(HirElse::ElseIf(else_if)) => vec![*else_if],
                    None => Vec::new(),
                };
                let else_inline = self.lower_branch(else_stmts, stmt.span, join);
                let rewritten = HirStmt::new(
                    HirStmtKind::If(HirIfStmt {
                        condition: ifs.condition,
                        then_block: then_inline,
                        else_arm: Some(HirElse::Block(else_inline)),
                    }),
                    stmt.span,
                );
                self.arms[cur].push(rewritten);
                join
            }

            // A bare scope block: post-drop-insertion its braces carry
            // no semantics (scope-exit cleanups are explicit
            // statements), so the statements flatten into the stream.
            HirStmtKind::Block(b) => self.lower_stmts(b.stmts, cur, Exit::Fallthrough),

            HirStmtKind::While(turning) => self.lower_loop(turning, cur),

            HirStmtKind::TryCatch(tc) if protected::is_cuttable(&tc) => {
                self.lower_try(tc, stmt.span, cur)
            }

            // Any other compound holds its await(s) in
            // value position (ternary branch, match arm, short-circuit
            // operand): `normalize` leaves those un-hoisted to preserve
            // evaluation order, and codegen lowers them inline. Keep the
            // statement verbatim — a valid inline suspension.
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
        let inline = mem::take(&mut self.arms[scratch]);
        HirBlock::new(inline, synth(span))
    }
}

#[cfg(test)]
mod tests {
    use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId};
    use axle_hir_core::naming::MACHINE_STATE_FIELD_INDEX;
    use axle_hir_core::verdict::MachineForm;

    use axle_hir::expr::{HirAssignExpr, HirAwait, HirCallExpr, HirCallTarget};
    use axle_hir::program::{HirFunction, HirTypeDef};
    use axle_hir::stmt::HirElse;

    use super::*;
    use crate::error::ErrorCode;
    use crate::hir_passes::concurrency::machine_lowering::frame;

    const AWAITED: u32 = 1;
    const PLAIN_VALUE: i128 = 5;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn node() -> HirNodeId {
        HirNodeId::new(0)
    }

    /// A bare `machine f(): i32 {}` — no params, no locals — just enough
    /// scaffolding for `frame::build_for` to mint a frame `TypeId` the
    /// segmenter appends pend slots onto.
    fn bare_machine_program() -> HirProgram {
        let mut p = HirProgram::new();
        p.push_function(HirFunction {
            id: FunctionId::new(0),
            name: "f".to_string(),
            machine: MachineForm::Unlowered,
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
    /// splits at, carrying `unwind` on the awaited node.
    fn await_stmt_carrying(local: u32, fid: u32, unwind: UnwindEdge) -> HirStmt {
        let awaited = HirExpr::new(
            node(),
            sp(),
            HirType::I32,
            HirExprKind::Await(HirAwait {
                future: Box::new(future_call(fid)),
                unwind,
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

    /// `l<local> = await g();` with no stamped unwind edge.
    fn await_stmt(local: u32, fid: u32) -> HirStmt {
        await_stmt_carrying(local, fid, UnwindEdge::default())
    }

    /// Two sequential awaits lower into a straight-line waterfall: arm 0 →
    /// arm 1 → arm 2, one predecessor edge per suspension, mirrored by the
    /// inverted successor view.
    #[test]
    fn test_lower_stmts_two_sequential_awaits_wires_waterfall_predecessors() {
        let mut program = bare_machine_program();
        let mut layout = frame::build_for(&mut program, 0, sp());
        let mut ids = NodeIdAllocator::new(0);
        let mut errors = Vec::new();
        let mut seg = Segmenter::new(&mut layout, &mut program, &mut ids, sp(), &mut errors);

        let stmts = vec![await_stmt(0, 1), await_stmt(0, 1)];
        let last = seg.lower_stmts(stmts, 0, Exit::Fallthrough);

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
        let mut program = bare_machine_program();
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
        // branch's own scratch arm); the post-await continuation (3) has the
        // scratch it suspended from as predecessor; the join (1) has both branch
        // continuations.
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

    /// The livelock hazard: a `__state = k` transition target the
    /// statement stream never continues into. Were the arm to vanish from the
    /// dispatch chain in release builds (`into_dispatch`'s empty-arm skip has
    /// no way to tell a legitimate scratch arm from a dropped reachable
    /// state), the runtime pump would loop forever re-entering a state with no
    /// arm. `into_dispatch` reports it as a typed E0001 rather than dropping
    /// it — the compiler rejects the program instead of emitting a binary
    /// that hangs.
    #[test]
    fn test_into_dispatch_reports_drift_when_a_targeted_arm_is_left_empty() {
        let mut program = bare_machine_program();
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
        assert_eq!(errors[0].code, ErrorCode::E0001);
        assert!(errors[0].message.contains("left empty"));
    }

    /// A targeted arm left empty is reported even when it is the highest
    /// index, which the reversed dispatch walk visits before any chain exists:
    /// arm 1 is a real transition target (`preds = [0]`) with no statement.
    #[test]
    fn test_into_dispatch_reports_drift_when_the_highest_arm_is_left_empty() {
        let mut program = bare_machine_program();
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
        assert_eq!(errors[0].code, ErrorCode::E0001);
        assert!(errors[0].message.contains("left empty"));
    }

    /// `CfgGraph::add_edge` rejects a target index it never saw pushed
    /// (`CfgError::EdgeNodeOutOfRange`); `record_edge` surfaces that as a
    /// diagnostic rather than propagating a panic, so a segmenter bug that
    /// somehow named an unminted arm is a reported compiler bug, not an ICE.
    #[test]
    fn test_record_edge_reports_out_of_range_target_instead_of_panicking() {
        let mut program = bare_machine_program();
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
        assert_eq!(errors[0].code, ErrorCode::E0001);
    }

    /// The freshly minted re-entry `Await` must CARRY the unwind edge the
    /// source `await` had. The node is built from scratch, so its edge would
    /// start unstamped; leaving it that way would make codegen's post-call
    /// unwind check replay nothing and leak every owned local live across the
    /// suspension.
    #[test]
    fn test_emit_suspension_reentry_await_carries_the_source_unwind_edge() {
        let mut program = bare_machine_program();
        let mut layout = frame::build_for(&mut program, 0, sp());
        let mut ids = NodeIdAllocator::new(0);
        let mut errors = Vec::new();

        let mut unwind = UnwindEdge::default();
        unwind.set(
            vec![HirStmt::new(HirStmtKind::Break, sp())],
            axle_hir_core::ids::CleanupSetId::UNSHAREABLE,
        );
        let stmt = await_stmt_carrying(0, 1, unwind);

        let mut seg = Segmenter::new(&mut layout, &mut program, &mut ids, sp(), &mut errors);
        let _ = seg.lower_stmts(vec![stmt], 0, Exit::Fallthrough);
        let carried: Vec<usize> = seg
            .arms
            .iter()
            .flatten()
            .filter_map(await_unwind_len)
            .collect();
        drop(seg);

        assert_eq!(
            carried,
            vec![1],
            "the one re-entry await carries the source edge's list: {carried:?}"
        );
    }

    /// The cleanup-list length of the `Await` inside a re-entry statement —
    /// bare (`await f;`) or through the slot assignment (`x = await f;`).
    fn await_unwind_len(stmt: &HirStmt) -> Option<usize> {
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
        Some(aw.unwind.cleanups().len())
    }

    /// `callee()` typed `ty` — the awaited handle, with the type the test picks.
    fn call_typed(ty: HirType) -> HirExpr {
        HirExpr::new(
            node(),
            sp(),
            ty,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(AWAITED)),
                args: Vec::new(),
                callee_span: sp(),
                effect: Default::default(),
            }),
        )
    }

    /// The value of the last `__state` store in `stmts`, when there is one.
    fn state_store_value(stmts: &[HirStmt]) -> Option<i128> {
        stmts.iter().rev().find_map(|stmt| {
            let HirStmtKind::Expression(e) = &stmt.kind else {
                return None;
            };
            let HirExprKind::Assign(a) = &e.kind else {
                return None;
            };
            let HirLValue::Field { index, .. } = &a.target else {
                return None;
            };
            if *index != MACHINE_STATE_FIELD_INDEX {
                return None;
            }
            let HirExprKind::IntLiteral(value) = a.value.kind else {
                return None;
            };
            Some(value)
        })
    }

    fn expect_if(stmt: &HirStmt) -> &HirIfStmt {
        let HirStmtKind::If(ifs) = &stmt.kind else {
            panic!("expected an if statement: {:?}", stmt.kind);
        };
        ifs
    }

    /// The dispatch `if` inside a machine's `while (true)` header.
    fn only_dispatch(block: &HirBlock) -> &HirIfStmt {
        let HirStmtKind::While(machine) = &block.stmts[0].kind else {
            panic!("the machine is a while loop");
        };
        expect_if(&machine.body.stmts[0])
    }

    /// The block the last `else` of a dispatch chain falls to.
    fn innermost_else(dispatch: &HirIfStmt) -> &HirBlock {
        let mut current = dispatch;
        loop {
            match &current.else_arm {
                Some(HirElse::ElseIf(next)) => current = expect_if(next),
                Some(HirElse::Block(block)) => return block,
                None => panic!("the dispatch chain must end in an else block"),
            }
        }
    }

    fn is_literal(stmt: &HirStmt, value: i128) -> bool {
        matches!(
            &stmt.kind,
            HirStmtKind::Expression(e) if matches!(e.kind, HirExprKind::IntLiteral(v) if v == value)
        )
    }

    /// A body with no await is one arm: the done store and a bare return close
    /// it, so the pump reads completion off word 0 and the resume ends.
    #[test]
    fn test_build_machine_zero_awaits_ends_the_arm_with_done_then_return() {
        let mut program = bare_machine_program();
        let mut layout = frame::build_for(&mut program, 0, sp());
        let mut ids = NodeIdAllocator::new(0);
        let mut errors = Vec::new();
        let value = HirExpr::new(
            node(),
            sp(),
            HirType::I32,
            HirExprKind::IntLiteral(PLAIN_VALUE),
        );
        let machine = build_machine(
            sp(),
            vec![HirStmt::new(HirStmtKind::Expression(value), sp())],
            &mut layout,
            &mut program,
            &mut ids,
            &mut errors,
        );
        assert!(errors.is_empty(), "{errors:?}");
        let arm = &only_dispatch(&machine).then_block.stmts;
        assert_eq!(arm.len(), 3, "the statement, the done store and the return");
        assert_eq!(
            state_store_value(&arm[1..2]),
            Some(i128::from(MACHINE_STATE_DONE))
        );
        assert!(matches!(arm[2].kind, HirStmtKind::Return(None)));
    }

    /// Three sequential awaits number their states one, two and three: each
    /// suspension stores the index of the arm that resumes it.
    #[test]
    fn test_lower_stmts_three_awaits_store_states_one_two_three() {
        let mut program = bare_machine_program();
        let mut layout = frame::build_for(&mut program, 0, sp());
        let mut ids = NodeIdAllocator::new(0);
        let mut errors = Vec::new();
        let mut seg = Segmenter::new(&mut layout, &mut program, &mut ids, sp(), &mut errors);

        let stmts = vec![
            await_stmt(0, AWAITED),
            await_stmt(0, AWAITED),
            await_stmt(0, AWAITED),
        ];
        let last = seg.lower_stmts(stmts, 0, Exit::Fallthrough);

        const SECOND_STATE: i128 = 2;
        const THIRD_STATE: i128 = 3;
        assert_eq!(last, 3, "three suspensions mint three re-entry arms");
        assert_eq!(state_store_value(&seg.arms[0]), Some(1));
        assert_eq!(state_store_value(&seg.arms[1]), Some(SECOND_STATE));
        assert_eq!(state_store_value(&seg.arms[2]), Some(THIRD_STATE));
    }

    /// The pend store writes the awaited future into its own slot, not into the
    /// state word: the re-entry reads the handle back from that slot.
    #[test]
    fn test_lower_stmts_pend_store_writes_the_future_into_its_slot() {
        let mut program = bare_machine_program();
        let mut layout = frame::build_for(&mut program, 0, sp());
        let mut ids = NodeIdAllocator::new(0);
        let mut errors = Vec::new();
        let mut seg = Segmenter::new(&mut layout, &mut program, &mut ids, sp(), &mut errors);

        seg.lower_stmts(vec![await_stmt(0, AWAITED)], 0, Exit::Fallthrough);

        let HirStmtKind::Expression(store) = &seg.arms[0][0].kind else {
            panic!("the pend store is an expression statement");
        };
        let HirExprKind::Assign(a) = &store.kind else {
            panic!("the pend store is an assignment");
        };
        let HirLValue::Field { index, .. } = &a.target else {
            panic!("the pend store writes a frame field");
        };
        assert_eq!(*index, 1, "the first pend slot follows the state word");
        assert!(
            matches!(a.value.kind, HirExprKind::Call(_)),
            "the slot holds the awaited future"
        );
    }

    /// A re-entry arm opens on the pending guard: a machine whose handle is still
    /// pending returns without touching its state, so the loop can run others.
    #[test]
    fn test_lower_stmts_reentry_arm_opens_on_the_pending_guard() {
        let mut program = bare_machine_program();
        let mut layout = frame::build_for(&mut program, 0, sp());
        let mut ids = NodeIdAllocator::new(0);
        let mut errors = Vec::new();
        let mut seg = Segmenter::new(&mut layout, &mut program, &mut ids, sp(), &mut errors);

        seg.lower_stmts(vec![await_stmt(0, AWAITED)], 0, Exit::Fallthrough);

        let HirStmtKind::If(guard) = &seg.arms[1][0].kind else {
            panic!("the re-entry arm opens on the guard");
        };
        assert!(
            matches!(
                &guard.condition.kind,
                HirExprKind::Unary(u)
                    if matches!(u.op, UnaryOp::LogicalNot)
                        && matches!(u.operand.kind, HirExprKind::HandleIsDone(_))
            ),
            "the guard tests the handle is not done"
        );
        assert_eq!(guard.then_block.stmts.len(), 1, "the guard yields once");
    }

    /// The re-entry keeps the source's store target: the awaited value lands in
    /// the variable the source assigned, once the future resolves.
    #[test]
    fn test_lower_stmts_reentry_assigns_the_awaited_value_to_the_source_target() {
        let mut program = bare_machine_program();
        let mut layout = frame::build_for(&mut program, 0, sp());
        let mut ids = NodeIdAllocator::new(0);
        let mut errors = Vec::new();
        let mut seg = Segmenter::new(&mut layout, &mut program, &mut ids, sp(), &mut errors);

        seg.lower_stmts(vec![await_stmt(0, AWAITED)], 0, Exit::Fallthrough);

        let reentry = seg.arms[1].last().expect("the re-entry statement");
        let HirStmtKind::Expression(e) = &reentry.kind else {
            panic!("the re-entry is an expression statement");
        };
        let HirExprKind::Assign(a) = &e.kind else {
            panic!("the re-entry assigns the awaited value");
        };
        assert!(matches!(a.target, HirLValue::Local(_)));
        assert!(matches!(a.value.kind, HirExprKind::Await(_)));
    }

    /// A bare `await f;` re-enters as a bare await: no assignment target is
    /// invented for a value nothing stores.
    #[test]
    fn test_lower_stmts_bare_await_reentry_has_no_assignment_target() {
        let mut program = bare_machine_program();
        let mut layout = frame::build_for(&mut program, 0, sp());
        let mut ids = NodeIdAllocator::new(0);
        let mut errors = Vec::new();
        let mut seg = Segmenter::new(&mut layout, &mut program, &mut ids, sp(), &mut errors);

        let bare = HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                node(),
                sp(),
                HirType::I32,
                HirExprKind::Await(HirAwait {
                    future: Box::new(future_call(AWAITED)),
                    unwind: Default::default(),
                }),
            )),
            sp(),
        );
        seg.lower_stmts(vec![bare], 0, Exit::Fallthrough);

        let reentry = seg.arms[1].last().expect("the re-entry statement");
        let HirStmtKind::Expression(e) = &reentry.kind else {
            panic!("the re-entry is an expression statement");
        };
        assert!(
            matches!(e.kind, HirExprKind::Await(_)),
            "the re-entry is the bare await"
        );
    }

    /// A handle that is not typed `Future<T>` is a frame-synthesis drift: it is
    /// reported as E0001, never silently re-entered as a unit value.
    #[test]
    fn test_emit_suspension_non_future_handle_reports_one_drift() {
        let mut program = bare_machine_program();
        let mut layout = frame::build_for(&mut program, 0, sp());
        let mut ids = NodeIdAllocator::new(0);
        let mut errors = Vec::new();
        let mut seg = Segmenter::new(&mut layout, &mut program, &mut ids, sp(), &mut errors);

        let stmt = HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                node(),
                sp(),
                HirType::I32,
                HirExprKind::Await(HirAwait {
                    future: Box::new(call_typed(HirType::I32)),
                    unwind: Default::default(),
                }),
            )),
            sp(),
        );
        seg.lower_stmts(vec![stmt], 0, Exit::Fallthrough);
        drop(seg);

        assert_eq!(errors.len(), 1, "{errors:?}");
        assert_eq!(errors[0].code, ErrorCode::E0001);
    }

    /// A frame that does not resolve to its struct is a drift: nothing is emitted
    /// for the suspension and no re-entry arm is minted for it.
    #[test]
    fn test_emit_suspension_on_a_non_struct_frame_reports_drift_and_mints_no_arm() {
        let mut program = bare_machine_program();
        let mut layout = frame::build_for(&mut program, 0, sp());
        let alias = program.push_type(HirTypeDef::Alias {
            name: "NotAFrame".to_string(),
            target: HirType::I32,
            span: sp(),
        });
        layout.type_id = alias;
        let mut ids = NodeIdAllocator::new(0);
        let mut errors = Vec::new();
        let mut seg = Segmenter::new(&mut layout, &mut program, &mut ids, sp(), &mut errors);

        seg.lower_stmts(vec![await_stmt(0, AWAITED)], 0, Exit::Fallthrough);

        assert_eq!(seg.arms.len(), 1, "a drift mints no re-entry arm");
        assert!(seg.arms[0].is_empty(), "a drift emits no suspension");
        drop(seg);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert_eq!(errors[0].code, ErrorCode::E0001);
    }

    /// A branch with no statements still transitions to the join: an empty
    /// branch must not fall through into the code after the `if`.
    #[test]
    fn test_lower_branch_without_statements_transitions_to_the_join() {
        let mut program = bare_machine_program();
        let mut layout = frame::build_for(&mut program, 0, sp());
        let mut ids = NodeIdAllocator::new(0);
        let mut errors = Vec::new();
        let mut seg = Segmenter::new(&mut layout, &mut program, &mut ids, sp(), &mut errors);

        let join = seg.new_arm();
        let inline = seg.lower_branch(Vec::new(), sp(), join);

        assert_eq!(state_store_value(&inline.stmts), Some(join as i128));
        assert_eq!(
            seg.graph.preds()[join].len(),
            1,
            "the branch's scratch arm is the join's predecessor"
        );
    }

    /// The else arm of an `if` whose then-branch suspends still transitions to
    /// the join; without it a path through the else would run off the machine.
    #[test]
    fn test_lower_compound_if_else_without_await_transitions_to_join() {
        let mut program = bare_machine_program();
        let mut layout = frame::build_for(&mut program, 0, sp());
        let mut ids = NodeIdAllocator::new(0);
        let mut errors = Vec::new();
        let mut seg = Segmenter::new(&mut layout, &mut program, &mut ids, sp(), &mut errors);

        let cond = HirExpr::new(node(), sp(), HirType::Bool, HirExprKind::BoolLiteral(true));
        let if_stmt = HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: cond,
                then_block: HirBlock::new(vec![await_stmt(0, AWAITED)], sp()),
                else_arm: Some(HirElse::Block(HirBlock::new(Vec::new(), sp()))),
            }),
            sp(),
        );
        let join = seg.lower_compound(if_stmt, 0);

        let branch = expect_if(seg.arms[0].last().expect("the rewritten if"));
        let Some(HirElse::Block(else_block)) = &branch.else_arm else {
            panic!("the else arm stays a block");
        };
        assert_eq!(state_store_value(&else_block.stmts), Some(join as i128));
        assert!(
            matches!(
                branch.then_block.stmts.last().map(|s| &s.kind),
                Some(HirStmtKind::Return(None))
            ),
            "a suspending then-branch ends on its return"
        );
    }

    /// A bare block holding a suspension is flattened into the stream: its await
    /// still splits the machine.
    #[test]
    fn test_lower_stmts_bare_block_with_an_await_still_splits_the_machine() {
        let mut program = bare_machine_program();
        let mut layout = frame::build_for(&mut program, 0, sp());
        let mut ids = NodeIdAllocator::new(0);
        let mut errors = Vec::new();
        let mut seg = Segmenter::new(&mut layout, &mut program, &mut ids, sp(), &mut errors);

        let block = HirStmt::new(
            HirStmtKind::Block(HirBlock::new(vec![await_stmt(0, AWAITED)], sp())),
            sp(),
        );
        let last = seg.lower_stmts(vec![block], 0, Exit::Fallthrough);

        assert_eq!(last, 1, "the flattened await mints one re-entry arm");
        assert_eq!(seg.graph.preds(), &[Vec::<usize>::new(), vec![0]]);
    }

    /// The statements after a suspension belong to its re-entry arm, not to the
    /// arm that suspended: a statement placed before the return never runs on
    /// resume.
    #[test]
    fn test_lower_stmts_statement_after_an_await_lands_in_the_reentry_arm() {
        let mut program = bare_machine_program();
        let mut layout = frame::build_for(&mut program, 0, sp());
        let mut ids = NodeIdAllocator::new(0);
        let mut errors = Vec::new();
        let mut seg = Segmenter::new(&mut layout, &mut program, &mut ids, sp(), &mut errors);

        let after = HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                node(),
                sp(),
                HirType::I32,
                HirExprKind::IntLiteral(PLAIN_VALUE),
            )),
            sp(),
        );
        seg.lower_stmts(vec![await_stmt(0, AWAITED), after], 0, Exit::Fallthrough);

        assert!(
            !seg.arms[0].iter().any(|stmt| is_literal(stmt, PLAIN_VALUE)),
            "the suspended arm holds no statement after its return"
        );
        assert!(
            seg.arms[1].iter().any(|stmt| is_literal(stmt, PLAIN_VALUE)),
            "the statement resumes in the re-entry arm"
        );
    }

    /// The innermost `else` of the dispatch chain returns: an arm that set the
    /// state and fell out of the chain would be re-dispatched without a bound.
    #[test]
    fn test_into_dispatch_innermost_else_returns_instead_of_falling_through() {
        let mut program = bare_machine_program();
        let mut layout = frame::build_for(&mut program, 0, sp());
        let mut ids = NodeIdAllocator::new(0);
        let mut errors = Vec::new();
        let mut seg = Segmenter::new(&mut layout, &mut program, &mut ids, sp(), &mut errors);

        let second = seg.new_arm();
        seg.record_edge(0, second);
        seg.arms[0].push(return_none(sp()));
        seg.arms[second].push(return_none(sp()));

        let dispatch = seg.into_dispatch();
        let innermost = innermost_else(expect_if(&dispatch));
        assert_eq!(innermost.stmts.len(), 1, "{:?}", innermost.stmts);
        assert!(matches!(innermost.stmts[0].kind, HirStmtKind::Return(None)));
    }

    /// A scratch arm that no transition names is drained into an inline block and
    /// is empty by design: it is not a drift.
    #[test]
    fn test_into_dispatch_empty_arm_without_a_transition_is_not_drift() {
        let mut program = bare_machine_program();
        let mut layout = frame::build_for(&mut program, 0, sp());
        let mut ids = NodeIdAllocator::new(0);
        let mut errors = Vec::new();
        let mut seg = Segmenter::new(&mut layout, &mut program, &mut ids, sp(), &mut errors);

        let _unlinked = seg.new_arm();
        seg.arms[0].push(return_none(sp()));
        let _ = seg.into_dispatch();

        assert!(errors.is_empty(), "{errors:?}");
    }
}
