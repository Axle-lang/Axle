//! The seam between the walk and the kernel [`StructuredBuilder`]: hand it the
//! shape of a construct, take back the frontier that follows.
//!
//! Split from the walk so one file holds *what the source looks like* and this
//! one holds *how a shape reaches the graph*. Everything here shares one rule:
//! a refusal sets `bailed`, never a swallowed edge. A dropped edge removes a
//! predecessor, hence a `meet`, and for this must-analysis fewer merges give a
//! *more precise* state — more facts "proven". Bailing keeps every check
//! instead; there is no third option that is safe.
//!
//! Stamp assembles no graph at all: it re-walks the identical HIR only to flip
//! the guard of each elided access, so every operation here is a no-op there and
//! the frontier it hands back is never read.

use std::mem;

use axle_hir::expr::HirExpr;

use axle_sema_kernel::graph::build::{Frontier, LoopOpening, LoopPlan, Shape};

use super::shape::Mode;
use super::Cfg;
use crate::hir_analyses::relational::domain::decompose::{decompose, to_edge, GuardOutcome};
use crate::hir_analyses::relational::domain::terms::Rel;
use crate::hir_analyses::relational::graph::cfg_types::Payload;

impl Cfg<'_> {
    /// The payload described so far, completed with the relations its guarded
    /// accesses leave behind, and cleared for the next node.
    pub(super) fn take_payload(&mut self) -> Payload {
        self.assume_established_bounds();
        mem::take(&mut self.cur)
    }

    /// Wire one construct from `from` and return the frontier that follows.
    pub(super) fn wire(&mut self, from: &Frontier, shape: Shape<Payload>) -> Frontier {
        let Some(b) = self.builder.as_mut() else {
            return Frontier::dead();
        };
        match b.step(from, shape) {
            Ok(step) => step.frontier(),
            Err(_) => {
                self.bailed = true;
                Frontier::dead()
            }
        }
    }

    /// Mint the condition node carrying `cond` and hand back the frontier each
    /// arm's assume-node is built from.
    pub(super) fn open_branch(&mut self, from: &Frontier, cond: Payload) -> (Frontier, Frontier) {
        let Some(b) = self.builder.as_mut() else {
            return (Frontier::dead(), Frontier::dead());
        };
        match b.open_branch(from, cond) {
            Ok(arms) => (arms.then_arm, arms.else_arm),
            Err(_) => {
                self.bailed = true;
                (Frontier::dead(), Frontier::dead())
            }
        }
    }

    /// Open a loop frame. `None` in Stamp, and on refusal — which bails.
    pub(super) fn open_loop(
        &mut self,
        from: &Frontier,
        plan: LoopPlan<Payload>,
    ) -> Option<LoopOpening> {
        let b = self.builder.as_mut()?;
        match b.open_loop(from, plan) {
            Ok(opening) => Some(opening),
            Err(_) => {
                self.bailed = true;
                None
            }
        }
    }

    /// Wire the latch from the body's tail back to the header, pop the frame,
    /// and return the frontier after the loop.
    pub(super) fn close_loop(&mut self, opening: LoopOpening, tail: &Frontier) -> Frontier {
        let Some(b) = self.builder.as_mut() else {
            return Frontier::dead();
        };
        match b.close_loop_with(opening.handle, tail) {
            Ok(after) => after,
            Err(_) => {
                self.bailed = true;
                Frontier::dead()
            }
        }
    }

    /// The payload of a synthetic assume-node: the difference edges the guard
    /// proves on the edge where it evaluated to `truth`.
    ///
    /// A node of its own rather than an edge annotation because the forward
    /// solver transfers per node: the then-arm must read `i < n` and the
    /// else-arm `i ≥ n`, and only a node can carry one without the other.
    pub(super) fn assume_payload(&mut self, cond: &HirExpr, truth: GuardOutcome) -> Payload {
        let mut payload = Payload::default();
        if let Mode::Stamp = self.mode {
            return payload;
        }
        let mut rels: Vec<Rel> = Vec::new();
        decompose(cond, truth, &mut rels, self.receiver);
        for r in rels {
            if let Some(edge) = to_edge(&mut self.keys, r) {
                payload.assume.push(edge);
            }
        }
        // Seed the `ContainerSize` edges a `i < recv.size()` guard proves.
        if let Some(ctx) = self.size_ctx {
            let mut seeds = Vec::new();
            ctx.guard_seeds(cond, truth, &mut self.keys, &mut seeds, self.receiver);
            payload.assume.extend(seeds);
        }
        payload
    }
}
