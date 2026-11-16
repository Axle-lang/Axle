//! Loops and loop exits of the path walk.
//!
//! A loop is walked as the cycle it is: the test, the body and the update run
//! together from the join of the entry state and the back edge, until the
//! header state stops changing. The state after the loop is the header's
//! failing test joined with every `break`, so the path that skips the body is
//! always one of them, and the only way to lose it is a loop whose test cannot
//! fail.

use std::mem;

use axle_hir::{HirBlock, HirExpr, HirExprKind};

use axle_sema_kernel::dataflow;

use super::{Path, Walk};

/// Turns beyond one per owed resource that a header may need: the turn that
/// introduces the resources the body declares, and the turn that confirms
/// nothing moved.
///
/// The header state only ascends a finite-height must-lattice: an owed
/// resource flips from `Released` to `Held` at most once, and nothing flips
/// back. A header therefore stabilises within `owed + LOOP_TURN_MARGIN` turns.
/// A run cut short anyway keeps an ascent of states some execution really
/// reaches at the header, so it can miss a refusal and never invents one.
const LOOP_TURN_MARGIN: u32 = 2;

/// Which end of a loop's cycle runs its test.
#[derive(Clone, Copy)]
pub(super) enum LoopOrder {
    /// `while`, `for`, `for … of`: the test runs before the body, so the body
    /// may run zero times.
    TestFirst,
    /// `do … while`: the body runs once before the test.
    BodyFirst,
}

/// Whether the test of a loop can end it.
#[derive(Clone, Copy)]
pub(super) enum LoopExit {
    /// The test can fail, so control can leave by it.
    Conditional,
    /// The test is absent or a literal `true`: only a `break` leaves.
    Never,
}

impl LoopExit {
    /// The exit of a loop tested by `test`; no test never fails.
    pub(super) fn of(test: Option<&HirExpr>) -> LoopExit {
        match test {
            Some(HirExpr {
                kind: HirExprKind::BoolLiteral(true),
                ..
            })
            | None => LoopExit::Never,
            Some(_) => LoopExit::Conditional,
        }
    }
}

/// The parts of one loop the walk re-runs together.
pub(super) struct LoopShape<'a> {
    pub(super) test: Option<&'a HirExpr>,
    pub(super) body: &'a HirBlock,
    pub(super) update: Option<&'a HirExpr>,
    pub(super) order: LoopOrder,
    pub(super) exit: LoopExit,
}

/// How control leaves a loop body early.
#[derive(Clone, Copy)]
pub(super) enum Jump {
    Break,
    Continue,
}

/// A loop the walk is inside: where its frames and handlers start, and the
/// states its early exits carry to their targets.
pub(super) struct LoopFrame {
    /// Frames at or above this index were opened inside the loop.
    frame_floor: usize,
    /// Handlers at or above this index were entered inside the loop.
    handler_floor: usize,
    /// The join of the states at every `break`.
    breaks: Path,
    /// The join of the states at every `continue`.
    continues: Path,
}

impl Walk<'_> {
    /// Walks `shape` as a cycle. The loop frame is opened here and closed here:
    /// the exits recorded inside it are what the state after the loop joins.
    pub(super) fn looping(&mut self, shape: LoopShape<'_>) {
        self.loops.push(LoopFrame {
            frame_floor: self.frames.len(),
            handler_floor: self.finally_releases.len(),
            breaks: Path::unreached(),
            continues: Path::unreached(),
        });
        let entry = self.path.clone();
        let turn_cap = self.loop_turn_cap();
        let header = dataflow::iterate_to_fixpoint(entry, turn_cap, |header| {
            self.path = header.clone();
            self.turn(&shape);
            header.join(&self.path)
        })
        .widened();
        self.path = header;
        match shape.order {
            LoopOrder::TestFirst => {
                if let Some(test) = shape.test {
                    self.expr(test);
                }
            }
            LoopOrder::BodyFirst => self.turn(&shape),
        }
        let normal_exit = match shape.exit {
            LoopExit::Conditional => mem::replace(&mut self.path, Path::unreached()),
            LoopExit::Never => Path::unreached(),
        };
        self.path = match self.loops.pop() {
            Some(finished) => normal_exit.join(&finished.breaks),
            None => normal_exit,
        };
    }

    /// The turns a loop header is allowed, derived from the height of the
    /// lattice it ascends; saturating, so a huge count still yields a bound.
    fn loop_turn_cap(&self) -> u32 {
        u32::try_from(self.owed.len())
            .unwrap_or(u32::MAX)
            .saturating_add(LOOP_TURN_MARGIN)
    }

    /// One trip around the cycle, ending at the state the back edge carries.
    fn turn(&mut self, shape: &LoopShape<'_>) {
        if let (Some(test), LoopOrder::TestFirst) = (shape.test, shape.order) {
            self.expr(test);
        }
        self.block(shape.body);
        self.merge_continues();
        if let Some(update) = shape.update {
            self.expr(update);
        }
        if let (Some(test), LoopOrder::BodyFirst) = (shape.test, shape.order) {
            self.expr(test);
        }
    }

    fn merge_continues(&mut self) {
        let merged = self
            .loops
            .last()
            .map(|frame| self.path.join(&frame.continues));
        if let Some(merged) = merged {
            self.path = merged;
        }
    }

    /// A `break` or `continue`: the resources declared inside the loop must be
    /// released here, and the state carries to the loop's exit or to its latch.
    pub(super) fn leave_loop(&mut self, jump: Jump) {
        let Some(target) = self.loops.last() else {
            self.path.diverge();
            return;
        };
        let frame_floor = target.frame_floor;
        let handler_floor = target.handler_floor;
        let view = self.path_after_finally(handler_floor);
        self.report_held(&view, frame_floor);
        if let Some(target) = self.loops.last_mut() {
            match jump {
                Jump::Break => target.breaks = target.breaks.join(&view),
                Jump::Continue => target.continues = target.continues.join(&view),
            }
        }
        self.path.diverge();
    }
}
