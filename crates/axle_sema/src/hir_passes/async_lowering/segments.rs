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
use axle_hir::{
    AwaitRuntime, CmpOp, HirAssignExpr, HirAwait, HirBlock, HirCmpBinary, HirExpr, HirExprKind,
    HirIfStmt, HirLValue, HirProgram, HirStmt, HirStmtKind, HirType, HirUnaryExpr, HirWhileStmt,
    LoopUnrollDirective, NodeIdAllocator, UnaryOp,
};

use crate::hir_passes::async_lowering::frame::FrameLayout;
use crate::hir_passes::async_lowering::rewrite::RefRewriter;
use crate::hir_passes::async_lowering::synth;

/// Build the machine body from the rewritten statement stream.
pub(super) fn build_machine(
    program_span: Span,
    stmts: Vec<HirStmt>,
    layout: &mut FrameLayout,
    program: &mut HirProgram,
    ids: &mut NodeIdAllocator,
) -> HirBlock {
    let span = synth(program_span);
    let mut b = Segmenter {
        layout,
        program,
        ids,
        arms: vec![Vec::new()],
        span,
        targeted: std::collections::HashSet::new(),
    };
    let last = b.lower_stmts(stmts, 0, Exit::FunctionEnd);
    // A void body may fall off its end — stamp DONE so the pump
    // terminates. Dead after a guaranteed return; DCE trims it.
    let done = b.rewriter().state_store(ASYNC_STATE_DONE, span);
    b.arms[last].push(done);
    b.arms[last].push(HirStmt::new(HirStmtKind::Return(None), span));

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
            vectorize_hint: None,
            arena_per_iteration: false,
            unroll_directive: LoopUnrollDirective::default(),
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
    /// Arm indices a `__state = k` store transitions *into* — the only
    /// arms the dispatch must keep. Lets `into_dispatch` assert its
    /// empty-arm skip never drops a real transition target; scratch arms
    /// are never recorded here.
    targeted: std::collections::HashSet<usize>,
}

impl Segmenter<'_> {
    fn rewriter(&mut self) -> RefRewriter<'_> {
        RefRewriter {
            layout: self.layout,
            ids: self.ids,
            current_span: self.span,
        }
    }

    fn new_arm(&mut self) -> usize {
        self.arms.push(Vec::new());
        self.arms.len() - 1
    }

    /// Lower `stmts` starting in arm `cur`; returns the arm holding the
    /// stream's end. `exit` is consumed only by branch streams (the
    /// top-level caller appends its own terminator).
    fn lower_stmts(&mut self, stmts: Vec<HirStmt>, mut cur: usize, exit: Exit) -> usize {
        for stmt in stmts {
            match try_extract_suspension(stmt) {
                Ok((slot_assign, fut)) => {
                    cur = self.emit_suspension(cur, slot_assign, fut);
                }
                Err(stmt) if stmt_contains_await(&stmt) => {
                    cur = self.lower_compound(*stmt, cur);
                }
                Err(stmt) => self.arms[cur].push(*stmt),
            }
        }
        if let Exit::Transition(join) = exit {
            let span = self.span;
            let store = self.rewriter().state_store(join as i64, span);
            self.arms[cur].push(store);
            self.targeted.insert(join);
        }
        cur
    }

    /// `frame.<slot> = await <fut>` → pend store + state store +
    /// suspend return in `cur`; the re-entry await lands in a fresh
    /// arm, which becomes the current one.
    fn emit_suspension(
        &mut self,
        cur: usize,
        slot_assign: Option<HirLValue>,
        fut: HirExpr,
    ) -> usize {
        let span = self.span;
        let next = self.new_arm();
        let handle_ty = fut.ty.clone();
        let pend_idx = self
            .layout
            .add_pend_slot(self.program, handle_ty.clone(), span);

        // frame.__pend_j = <fut>;
        let frame_tid = self.layout.type_id;
        let pend_store = {
            let mut rw = self.rewriter();
            let receiver = rw.frame_receiver(span);
            HirStmt::new(
                HirStmtKind::Expression(HirExpr::new(
                    self.ids.fresh(),
                    span,
                    HirType::Unit,
                    HirExprKind::Assign(HirAssignExpr {
                        target: HirLValue::Field {
                            receiver: Box::new(receiver),
                            index: pend_idx,
                            origin: frame_tid,
                        },
                        value: Box::new(fut),
                    }),
                )),
                span,
            )
        };
        self.arms[cur].push(pend_store);
        let state_store = self.rewriter().state_store(next as i64, span);
        self.arms[cur].push(state_store);
        self.arms[cur].push(HirStmt::new(HirStmtKind::Return(None), span));
        // Record `next` as a real transition target so `into_dispatch`'s
        // empty-arm skip asserts it is never dropped.
        self.targeted.insert(next);

        // Re-entry guard: a machine whose dependency is still pending
        // yields right back (bare return, state untouched) so the loop can
        // advance other machines; the consume await runs only once done.
        let guard_read = self
            .rewriter()
            .field_read(pend_idx, handle_ty.clone(), span);
        let is_done = HirExpr::new(
            self.ids.fresh(),
            span,
            HirType::Bool,
            HirExprKind::FutureIsDone(Box::new(guard_read)),
        );
        let not_done = HirExpr::new(
            self.ids.fresh(),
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
                then_block: HirBlock::new(
                    vec![HirStmt::new(HirStmtKind::Return(None), span)],
                    span,
                ),
                else_block: None,
                else_if: None,
            }),
            span,
        );
        self.arms[next].push(guard);

        // Re-entry: <slot> = await frame.__pend_j;
        let pend_read = self
            .rewriter()
            .field_read(pend_idx, handle_ty.clone(), span);
        // `handle_ty` is always `Future<T>` (Coro) or `Task<T>` (Thread),
        // since only a sema-typed `Await` reaches here. The `other` arm is
        // unreachable on valid HIR, kept explicit so a future variant trips
        // a debug panic instead of a silent miscompile.
        let (result_ty, runtime) = match &handle_ty {
            HirType::Future(t) => ((**t).clone(), AwaitRuntime::Coro),
            HirType::Task(t) => ((**t).clone(), AwaitRuntime::Thread),
            other => {
                // Release falls back to a well-formed `(Unit, Coro)` that
                // codegen rejects loudly rather than miscompiling.
                debug_assert!(
                    false,
                    "emit_suspension: handle type is not Future/Task: {:?}. \
                     Normaliser or type-checker drifted — compiler bug",
                    other
                );
                (HirType::Unit, AwaitRuntime::Coro)
            }
        };
        let awaited = HirExpr::new(
            self.ids.fresh(),
            span,
            result_ty,
            HirExprKind::Await(HirAwait {
                future: Box::new(pend_read),
                runtime,
            }),
        );
        let reentry = match slot_assign {
            Some(target) => HirStmt::new(
                HirStmtKind::Expression(HirExpr::new(
                    self.ids.fresh(),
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
                let else_stmts = match (ifs.else_block, ifs.else_if) {
                    (Some(b), _) => b.stmts,
                    (None, Some(else_if)) => vec![*else_if],
                    (None, None) => Vec::new(),
                };
                let else_inline = self.lower_branch(else_stmts, stmt.span, join);
                let rewritten = HirStmt::new(
                    HirStmtKind::If(HirIfStmt {
                        condition: ifs.condition,
                        then_block: then_inline,
                        else_block: Some(else_inline),
                        else_if: None,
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
            if body.is_empty() && chain.is_some() {
                // Only scratch arms (drained into an inline block) are
                // legitimately empty; a transition target is always filled,
                // so skipping a *targeted* empty arm would drop a reachable
                // `__state == k` and livelock the machine — assert it.
                debug_assert!(
                    !self.targeted.contains(&k),
                    "into_dispatch dropped an empty arm {k} that a state_store \
                     transitions into — async machine would livelock; \
                     segmenter invariant violated (compiler bug)"
                );
                continue;
            }
            let cond = self.state_eq(k as i64, span);
            let if_stmt = HirStmt::new(
                HirStmtKind::If(HirIfStmt {
                    condition: cond,
                    then_block: HirBlock::new(body, span),
                    else_block: None,
                    else_if: chain.take().map(Box::new),
                }),
                span,
            );
            chain = Some(if_stmt);
        }
        // The last arm always carries the seeded DONE-store + `Return`, so
        // the fallback is unreachable on a well-formed machine — a neutral
        // `return;` guard-rail, not a panic, if a refactor empties every arm.
        chain.unwrap_or_else(|| HirStmt::new(HirStmtKind::Return(None), span))
    }

    /// `frame.__state == k`
    fn state_eq(&mut self, k: i64, span: Span) -> HirExpr {
        let state = self.rewriter().field_read(0, HirType::I64, span);
        let lit = HirExpr::new(
            self.ids.fresh(),
            span,
            HirType::I64,
            HirExprKind::IntLiteral(k),
        );
        HirExpr::new(
            self.ids.fresh(),
            span,
            HirType::Bool,
            HirExprKind::CmpBinary(HirCmpBinary {
                op: CmpOp::Eq,
                lhs: Box::new(state),
                rhs: Box::new(lit),
                unified_ty: HirType::I64,
            }),
        )
    }
}

/// Try to consume `stmt` as the uniform suspension shape
/// (`<lvalue> = await <fut>` or bare `await <fut>`); give the
/// statement back untouched when it isn't one.
fn try_extract_suspension(stmt: HirStmt) -> Result<(Option<HirLValue>, HirExpr), Box<HirStmt>> {
    let span = stmt.span;
    match stmt.kind {
        HirStmtKind::Expression(e) => {
            let HirExpr {
                id,
                span: e_span,
                ty,
                kind,
            } = e;
            match kind {
                HirExprKind::Await(aw) => Ok((None, *aw.future)),
                HirExprKind::Assign(a) => {
                    let HirAssignExpr { target, value } = a;
                    let HirExpr {
                        id: v_id,
                        span: v_span,
                        ty: v_ty,
                        kind: v_kind,
                    } = *value;
                    match v_kind {
                        HirExprKind::Await(aw) => Ok((Some(target), *aw.future)),
                        other => Err(Box::new(HirStmt::new(
                            HirStmtKind::Expression(HirExpr::new(
                                id,
                                e_span,
                                ty,
                                HirExprKind::Assign(HirAssignExpr {
                                    target,
                                    value: Box::new(HirExpr::new(v_id, v_span, v_ty, other)),
                                }),
                            )),
                            span,
                        ))),
                    }
                }
                other => Err(Box::new(HirStmt::new(
                    HirStmtKind::Expression(HirExpr::new(id, e_span, ty, other)),
                    span,
                ))),
            }
        }
        other => Err(Box::new(HirStmt::new(other, span))),
    }
}

/// `true` when any await lives anywhere inside the statement.
pub(super) fn stmt_contains_await(stmt: &HirStmt) -> bool {
    use axle_hir::visitor::{walk_hir_stmt, HirVisit};
    struct Finder(bool);
    impl HirVisit for Finder {
        fn visit_expr(&mut self, e: &HirExpr) {
            if matches!(e.kind, HirExprKind::Await(_)) {
                self.0 = true;
            }
            axle_hir::visitor::walk_hir_expr(self, e);
        }
    }
    let mut f = Finder(false);
    walk_hir_stmt(&mut f, stmt);
    f.0
}
