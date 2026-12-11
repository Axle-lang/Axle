//! Loops and loop exits of the path walk.
//!
//! A loop is walked as the cycle it is: the test, the body and the update run
//! together from the join of the entry state and the back edge, until the
//! header state stops changing. The state after the loop is the header's
//! failing test joined with every `break`, so the path that skips the body is
//! always one of them, and the only way to lose it is a loop whose test cannot
//! fail.

use std::mem;

use axle_hir::expr::HirExpr;

use axle_sema_facts::cfg::loop_parts::{LoopExit, LoopParts, TestOrder};
use axle_sema_kernel::dataflow;
use axle_sema_kernel::dataflow::loop_cycle::{CycleVerdict, TurnBound};
use axle_sema_kernel::dataflow::loop_jumps::{Jump, Recorded};

use super::{Path, Walk};

/// Steps beyond one per owed resource that a header may climb: the turn that
/// introduces the resources the body declares.
///
/// The header state ascends a finite-height lattice: an owed resource flips
/// from `Released` to `Held` at most once, and nothing flips back. A header
/// therefore stabilises within `owed + INTRODUCING_STEPS` steps.
///
/// A walk that does not is refused: every owed resource is reported unreleased
/// and the path falls back to the loop's entry. That is the lattice's top —
/// "held" on every resource — so it can refuse a program that releases
/// everything, and it can never accept one that leaks. A truncated ascent kept
/// instead would hold fewer resources than a path really reaches, and a leak
/// would pass.
const INTRODUCING_STEPS: usize = 1;

/// Where a loop's frames and handlers start: a jump out of it must release what
/// the loop opened above these and nothing below.
pub(super) struct LoopFloors {
    /// Frames at or above this index were opened inside the loop.
    frame_floor: usize,
    /// Handlers at or above this index were entered inside the loop.
    handler_floor: usize,
}

impl Walk<'_> {
    /// Walks `shape` as a cycle. The loop frame is opened here and closed here:
    /// the exits recorded inside it are what the state after the loop joins.
    pub(super) fn looping(&mut self, shape: LoopParts<'_>) {
        self.loops.open(LoopFloors {
            frame_floor: self.frames.len(),
            handler_floor: self.finally_releases.len(),
        });
        let entry = self.path.clone();
        let bound = self.loop_turn_bound();
        let verdict = dataflow::loop_cycle::settle_loop_cycle(entry, bound, |header| {
            self.path = header.clone();
            self.turn(&shape);
            header.join(&self.path)
        });
        self.path = match verdict {
            CycleVerdict::Settled(header) => header,
            CycleVerdict::Unsettled(unsettled) => {
                self.unreleased.extend(self.owed.keys().copied());
                unsettled.entry
            }
        };
        match shape.order {
            TestOrder::BeforeBody => {
                if let Some(test) = shape.test {
                    self.outside_the_loop(test);
                }
            }
            TestOrder::AfterBody => self.turn(&shape),
        }
        let normal_exit = match shape.exit {
            LoopExit::ByTest => mem::replace(&mut self.path, Path::unreached()),
            LoopExit::OnlyByBreak => Path::unreached(),
        };
        self.path = match self.loops.close() {
            Some(finished) => finished
                .breaks
                .iter()
                .fold(normal_exit, |exit, broken| exit.join(broken)),
            None => normal_exit,
        };
    }

    /// The turns a loop header is allowed, derived from the height of the
    /// lattice it ascends: one step per owed resource and the turn that
    /// introduces what the body declares.
    fn loop_turn_bound(&self) -> TurnBound {
        TurnBound::for_ascent(self.owed.len().saturating_add(INTRODUCING_STEPS))
    }

    /// One trip around the cycle, ending at the state the back edge carries.
    fn turn(&mut self, shape: &LoopParts<'_>) {
        if let (Some(test), TestOrder::BeforeBody) = (shape.test, shape.order) {
            self.outside_the_loop(test);
        }
        self.block(shape.body);
        self.merge_continues();
        if let Some(update) = shape.update {
            self.outside_the_loop(update);
        }
        if let (Some(test), TestOrder::AfterBody) = (shape.test, shape.order) {
            self.outside_the_loop(test);
        }
    }

    /// Walk a part of the loop its own jumps are not written in: a `break` or
    /// `continue` in the test or the update leaves the enclosing loop
    /// ([`LoopParts`]), and must release what that loop's body holds.
    fn outside_the_loop(&mut self, part: &HirExpr) {
        let this_loop = self.loops.suspend();
        self.expr(part);
        self.loops
            .resume(this_loop)
            .expect("a part walked outside its loop closes every loop it opens");
    }

    fn merge_continues(&mut self) {
        let merged = self.loops.innermost().map(|frame| {
            frame
                .continues
                .iter()
                .fold(self.path.clone(), |path, continued| path.join(continued))
        });
        if let Some(merged) = merged {
            self.path = merged;
        }
    }

    /// A `break` or `continue`: the resources declared inside the loop must be
    /// released here, and the state carries to the loop's exit or to its latch.
    pub(super) fn leave_loop(&mut self, jump: Jump) {
        let Some(target) = self.loops.innermost() else {
            self.path.diverge();
            return;
        };
        let frame_floor = target.payload.frame_floor;
        let handler_floor = target.payload.handler_floor;
        let view = self.path_after_finally(handler_floor);
        self.report_held(&view, frame_floor);
        match self.loops.record(jump, view) {
            // `innermost` answered above, so the jump has a loop to leave.
            Recorded::InLoop | Recorded::OutsideEveryLoop => {}
        }
        self.path.diverge();
    }
}
