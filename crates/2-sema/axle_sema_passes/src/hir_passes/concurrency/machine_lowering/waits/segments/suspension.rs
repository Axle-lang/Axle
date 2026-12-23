//! One cut: what the machine does before it returns to wait, and what it does
//! when it is resumed.
//!
//! ```text
//! arm k   : …; __pend = <fut>; __deadline = <instant>; __state = k+1; return;
//! arm k+1 : if (!is_done(__pend, until __deadline)) { return; }
//!           <target> = await __pend until __deadline; …
//! ```
//!
//! A wait without a deadline has no `__deadline`. One with a deadline stores the
//! instant, never the delay: a machine resumed many times waits once.

use axle_hir_core::ty::HirType;

use axle_hir::build::NodeBuilder;
use axle_hir::expr::{
    HirAssignExpr, HirAwait, HirAwaitTimeout, HirExpr, HirExprKind, HirLValue, HirWaitOver,
    UnwindEdge,
};
use axle_hir::stmt::{HirStmt, HirStmtKind};

use crate::hir_passes::concurrency::machine_lowering::waits::extract::{
    only_if, return_none, Suspension, Wait,
};

use super::Segmenter;

/// Where the frame keeps a wait while the machine is suspended on it.
struct WaitSlots {
    pend: u32,
    handle_ty: HirType,
    deadline: Option<u32>,
}

impl Segmenter<'_> {
    /// Cut the stream at `suspension`: arm `cur` ends on the wait, and the
    /// re-entry opens a fresh arm, which becomes the current one.
    pub(super) fn emit_suspension(&mut self, cur: usize, suspension: Suspension) -> usize {
        let Suspension { target, wait } = suspension;

        // Slots first: a frame that refuses one is a drift, reported with no
        // partial arm built.
        let Some(slots) = self.slots_for(&wait) else {
            self.report_drift("the coroutine frame did not resolve to its synthesised struct");
            return cur;
        };
        let next = self.new_arm();
        self.suspend(cur, next, &slots, wait.future, wait.deadline);

        let guard = self.reentry_guard(&slots);
        let reentry = self.reentry(&slots, target, wait.unwind);
        self.arms[next].extend([guard, reentry]);
        next
    }

    fn slots_for(&mut self, wait: &Wait) -> Option<WaitSlots> {
        let span = self.span;
        let handle_ty = wait.future.ty.clone();
        let pend = self
            .layout
            .add_pend_slot(self.program, handle_ty.clone(), span)?;
        let deadline = match wait.deadline {
            Some(_) => Some(self.layout.add_deadline_slot(self.program, span)?),
            None => None,
        };
        Some(WaitSlots {
            pend,
            handle_ty,
            deadline,
        })
    }

    /// End arm `cur` on the wait: file what it waits for, move the state to
    /// `next` and return.
    fn suspend(
        &mut self,
        cur: usize,
        next: usize,
        slots: &WaitSlots,
        future: HirExpr,
        deadline: Option<HirExpr>,
    ) {
        let span = self.span;
        let pend_store = self.rewriter().field_store(slots.pend, future, span);
        self.arms[cur].push(pend_store);
        if let Some((slot, instant)) = slots.deadline.zip(deadline) {
            let deadline_store = self.rewriter().field_store(slot, instant, span);
            self.arms[cur].push(deadline_store);
        }
        let state_store = self.rewriter().state_store(next as i128, span);
        self.arms[cur].push(state_store);
        self.arms[cur].push(return_none(span));

        // Record `next` as a real transition target so `into_dispatch`'s
        // empty-arm skip reports it as a drift if it is ever dropped.
        self.record_edge(cur, next);
    }

    /// `if (!is_done(..)) { return; }`: a machine whose wait is not over yields
    /// right back, its state untouched, so the loop can advance the others.
    fn reentry_guard(&mut self, slots: &WaitSlots) -> HirStmt {
        let span = self.span;
        let wait = HirWaitOver {
            handle: self.read_handle(slots),
            deadline: self.read_deadline(slots),
        };
        let is_over = self.build_expr(span, HirType::Bool, HirExprKind::HandleIsDone(wait));
        let not_over = self.build_not(span, is_over);
        only_if(not_over, vec![return_none(span)], span)
    }

    /// `<target> = await __pend;`, bounded by `__deadline` when the wait was.
    ///
    /// `unwind` is the edge of the wait as written, its locals already moved to
    /// frame fields: this node is the one codegen replays it from.
    fn reentry(
        &mut self,
        slots: &WaitSlots,
        target: Option<HirLValue>,
        unwind: UnwindEdge,
    ) -> HirStmt {
        let span = self.span;
        let ty = self.awaited_type(slots);
        let future = self.read_handle(slots);
        let wait = match self.read_deadline(slots) {
            Some(deadline) => HirExprKind::AwaitTimeout(HirAwaitTimeout {
                future,
                deadline,
                unwind,
            }),
            None => HirExprKind::Await(HirAwait { future, unwind }),
        };
        let awaited = self.build_expr(span, ty, wait);
        let whole = match target {
            Some(target) => self.build_expr(
                span,
                HirType::Unit,
                HirExprKind::Assign(HirAssignExpr {
                    target,
                    value: Box::new(awaited),
                }),
            ),
            None => awaited,
        };
        HirStmt::new(HirStmtKind::Expression(whole), span)
    }

    /// The `T` of the awaited `Future<T>`. Sema types every wait over one, so
    /// another type is a drift, reported on a well-formed `Unit` path.
    fn awaited_type(&mut self, slots: &WaitSlots) -> HirType {
        match slots.handle_ty.future_value() {
            Some(value) => value.clone(),
            None => {
                self.report_drift("an awaited handle is not typed Future<T>");
                HirType::Unit
            }
        }
    }

    fn read_handle(&mut self, slots: &WaitSlots) -> Box<HirExpr> {
        let span = self.span;
        let ty = slots.handle_ty.clone();
        Box::new(self.rewriter().field_read(slots.pend, ty, span))
    }

    fn read_deadline(&mut self, slots: &WaitSlots) -> Option<Box<HirExpr>> {
        let span = self.span;
        let slot = slots.deadline?;
        let read = self.rewriter().field_read(slot, HirType::I64, span);
        Some(Box::new(read))
    }
}

#[cfg(test)]
#[allow(clippy::wildcard_enum_match_arm)]
mod tests {
    use axle_hir_core::naming::DEADLINE_FN;

    use axle_hir::expr::HirCallTarget;
    use axle_hir::program::HirProgram;
    use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};

    use super::super::super::super::test_programs::{machine_of_probe, needs_no_stack, spawning};
    use super::*;

    const PRELUDE: &str = "use std::lang::TimeoutException;\n\
        fn tick(n : i32) : i32 { sleep(1); return n; }\n";

    /// What the machine of `probe` does about its waits, in walk order. A slot is
    /// a frame field, `None` for an operand that is anything else.
    #[derive(Default)]
    struct Waits {
        /// The handle and the deadline each guard asks about.
        guards: Vec<(Option<u32>, Option<u32>)>,
        /// The handle and the deadline each bounded wait consumes.
        bounded: Vec<(Option<u32>, Option<u32>)>,
        /// The handle each plain `await` consumes.
        plain: Vec<Option<u32>>,
        /// The slot each read of the clock is stored in.
        clock_stores: Vec<Option<u32>>,
        /// Every read of the clock, stored or not.
        clock_reads: usize,
    }

    struct WaitReader<'a> {
        program: &'a HirProgram,
        waits: Waits,
    }

    impl WaitReader<'_> {
        fn reads_the_clock(&self, expr: &HirExpr) -> bool {
            let HirExprKind::Call(call) = &expr.kind else {
                return false;
            };
            match call.target {
                HirCallTarget::Function(fid) => {
                    self.program.functions[fid.0 as usize].name == DEADLINE_FN
                }
                _ => false,
            }
        }
    }

    impl HirVisit for WaitReader<'_> {
        fn visit_expr(&mut self, expr: &HirExpr) {
            self.waits.clock_reads += usize::from(self.reads_the_clock(expr));
            match &expr.kind {
                HirExprKind::HandleIsDone(wait) => {
                    let deadline = wait.deadline.as_deref().and_then(slot);
                    self.waits.guards.push((slot(&wait.handle), deadline));
                }
                HirExprKind::AwaitTimeout(wait) => {
                    let slots = (slot(&wait.future), slot(&wait.deadline));
                    self.waits.bounded.push(slots);
                }
                HirExprKind::Await(wait) => self.waits.plain.push(slot(&wait.future)),
                HirExprKind::Assign(store) if self.reads_the_clock(&store.value) => {
                    let HirLValue::Field { index, .. } = &store.target else {
                        panic!("a deadline is stored in the frame");
                    };
                    self.waits.clock_stores.push(Some(*index));
                }
                _ => {}
            }
            walk_hir_expr(self, expr);
        }
    }

    fn slot(expr: &HirExpr) -> Option<u32> {
        match &expr.kind {
            HirExprKind::Field(field) => Some(field.index),
            _ => None,
        }
    }

    fn waits_of(body: &str) -> Waits {
        let program = spawning(PRELUDE, body);
        let mut reader = WaitReader {
            program: &program,
            waits: Waits::default(),
        };
        walk_hir_block(&mut reader, machine_of_probe(&program));
        reader.waits
    }

    /// The clock is read once, where the wait begins: a re-entry that read it
    /// again would push its own deadline back at every resume.
    #[test]
    fn test_suspension_a_deadline_is_read_once_and_kept_in_the_frame() {
        let waits = waits_of("let f : Future<i32> = spawn tick(n); return await f.timeout(5);");
        assert_eq!(waits.clock_reads, 1);
        assert_eq!(waits.clock_stores.len(), 1);

        let stored = waits.clock_stores[0];
        assert_eq!(waits.guards.len(), 1);
        assert_eq!(waits.guards[0].1, stored, "the guard asks by the deadline");
        assert_eq!(
            waits.bounded, waits.guards,
            "the consume names the same slots"
        );
        assert_ne!(
            waits.bounded[0].0, stored,
            "the handle has a slot of its own"
        );
    }

    #[test]
    fn test_suspension_a_wait_without_a_deadline_has_no_slot_for_one() {
        let waits = waits_of("return await spawn tick(n);");
        assert_eq!(waits.clock_reads, 0);
        assert!(waits.bounded.is_empty());
        assert_eq!(waits.guards.len(), 1);
        assert_eq!(waits.guards[0].1, None);
        assert_eq!(waits.plain, [waits.guards[0].0]);
    }

    /// Each wait files its own instant: the second is not the first's.
    #[test]
    fn test_suspension_two_deadlines_have_two_slots() {
        let waits =
            waits_of("return await (spawn tick(1)).timeout(5) + await (spawn tick(2)).timeout(6);");
        assert_eq!(waits.clock_stores.len(), 2);
        assert_ne!(waits.clock_stores[0], waits.clock_stores[1]);
        assert_eq!(waits.bounded.len(), 2);
    }

    #[test]
    fn test_suspension_a_bounded_wait_needs_no_stack_wherever_it_is_cut() {
        for body in [
            "return await (spawn tick(n)).timeout(5);",
            "await (spawn tick(n)).timeout(5); return n;",
            "var r : i32 = 0; r = await (spawn tick(n)).timeout(5); return r;",
            "return 1 + await (spawn tick(n)).timeout(5) * 2;",
            "return await (spawn tick(n)).timeout(tick(5));",
            "if (n > 0) { return await (spawn tick(n)).timeout(5); } return 0;",
            "if (await (spawn tick(n)).timeout(5) == 1) { return 1; } return 0;",
            "var r : i32 = 0; for (i of 0..n) { r = r + await (spawn tick(i)).timeout(5); } return r;",
            "while (await (spawn tick(n)).timeout(5) > 9) { } return n;",
            "try { return await (spawn tick(n)).timeout(5); } catch e : TimeoutException { return 9; }",
        ] {
            let program = spawning(PRELUDE, body);
            assert!(needs_no_stack(&program), "{body}");
        }
    }

    /// An operand that may not run is not cut, with a deadline or without.
    #[test]
    fn test_suspension_a_bounded_wait_in_a_ternary_keeps_its_stack() {
        let program = spawning(
            PRELUDE,
            "return n > 0 ? await (spawn tick(n)).timeout(5) : 0;",
        );
        assert!(!needs_no_stack(&program));
    }
}
