//! How control enters the handlers of a `try`, and from which of its points.
//!
//! Entry: the descent, at a node that may raise or at a `try`. Exit: the edges
//! into the handlers, wired the way the caller's question reads them.

use axle_hir::stmt::{HirBlock, HirTryCatchStmt};

use axle_sema_kernel::graph::build::{Frontier, Shape};

use super::{Descend, Descent, Part};

/// Where the handlers of a `try` are entered from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HandlerWiring {
    /// The entry of the `try`, so nothing inside dominates a handler: the safe
    /// side of a *must* question.
    FromTheEntry,
    /// Every point of the block that can raise, and no other: what a *may*
    /// question asks, exact as long as [`Descend::raises`] is.
    FromEveryRaise,
}

/// Where a node can raise, relative to its own effect.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RaisePoint<Node> {
    /// It never raises.
    Nowhere,
    /// Before its effect: a handler sees the state the node was entered with.
    BeforeItsEffect,
    /// With its effect done: a handler sees the state the node leaves.
    AfterItsEffect,
    /// With an effect of its own, neither none nor the whole: a handler sees what this
    /// payload does to the state the node was entered with.
    WithEffect(Node),
}

impl<D: Descend> Descent<'_, D> {
    pub(super) fn raises(&mut self, part: Part<'_>) -> RaisePoint<D::Node> {
        match self.open_tries.is_empty() {
            true => RaisePoint::Nowhere,
            false => self.d.raises(part),
        }
    }

    /// Lead the raise of the node minted as `node`, entered from `entry`, to the
    /// open handlers. An unreachable construct minted none and raises nothing.
    pub(super) fn note_raise(
        &mut self,
        raises: RaisePoint<D::Node>,
        entry: &Frontier,
        node: usize,
    ) {
        if self.builder.node_count() == node {
            return;
        }
        let raised_at = match raises {
            RaisePoint::Nowhere => return,
            RaisePoint::BeforeItsEffect => entry.clone(),
            RaisePoint::AfterItsEffect => Frontier::at(node),
            RaisePoint::WithEffect(payload) => self.wire(entry, Shape::Leaf { payload }),
        };
        for raised in &mut self.open_tries {
            raised.push(raised_at.clone());
        }
    }

    /// What an exit runs once it is out of the innermost `try`: its raises lead
    /// to the handlers around that one.
    pub(super) fn outside_try(&mut self, outside: &HirBlock, entry: Frontier) -> Frontier {
        let left = self.open_tries.pop();
        let tail = self.block(outside, entry);
        self.open_tries.extend(left);
        tail
    }

    /// `try { p } catch { h } finally { f }`, its handlers entered the way the
    /// caller's question asks.
    pub(super) fn try_catch(&mut self, s: &HirTryCatchStmt, entry: Frontier) -> Frontier {
        match D::HANDLERS {
            HandlerWiring::FromTheEntry => self.try_from_its_entry(s, entry),
            HandlerWiring::FromEveryRaise => self.try_from_every_raise(s, entry),
        }
    }

    /// Every handler is entered from the points of `p` that raise, and from
    /// nowhere else.
    ///
    /// A `finally` is refused: it also runs on the way out of a `return` or of an
    /// exception no handler takes, two paths this graph has no edge for.
    fn try_from_every_raise(&mut self, s: &HirTryCatchStmt, entry: Frontier) -> Frontier {
        if s.finally_block.is_some() {
            return self.bail();
        }
        self.open_tries.push(Vec::new());
        let mut tails = vec![self.block(&s.try_block, entry)];
        let mut raised = Frontier::union(&self.open_tries.pop().unwrap_or_default());
        if let Some(payload) = self.d.enters_handlers_of(s) {
            raised = self.wire(&raised, Shape::Leaf { payload });
        }
        for catch in &s.catches {
            tails.push(self.block(&catch.body, raised.clone()));
        }
        if self.bailed {
            return Frontier::dead();
        }
        let join = self.d.node(Part::Synthetic);
        match self.builder.close_branch(&tails, join) {
            Ok(joined) => joined,
            Err(_) => self.bail(),
        }
    }

    /// The handler hangs off a synthetic test at the **entry** of the try, not
    /// off its end. Control can leave the protected block at any point, so
    /// wiring the handler after the try would say every statement in it runs
    /// first — and a handler dominated by the try's body is exactly the claim
    /// that licenses eliding a guard the throw skipped.
    ///
    /// `finally` follows the join, because it runs whichever path was taken.
    fn try_from_its_entry(&mut self, s: &HirTryCatchStmt, entry: Frontier) -> Frontier {
        let test = self.d.node(Part::Synthetic);
        let arms = match self.builder.open_branch(&entry, test) {
            Ok(arms) => arms,
            Err(_) => return self.bail(),
        };
        let protected = self.block(&s.try_block, arms.then_arm);

        // Every handler is reachable from the same point, and none from
        // another: two catch clauses are alternatives, not a sequence.
        let handler_entry = arms.else_arm;
        let mut tails = vec![protected];
        for catch in &s.catches {
            if self.bailed {
                return Frontier::dead();
            }
            let tail = self.block(&catch.body, handler_entry.clone());
            tails.push(tail);
        }
        if s.catches.is_empty() {
            // A bare `try`/`finally`: the exceptional path leaves the block
            // without running a handler, and still reaches the finally.
            tails.push(handler_entry);
        }
        if self.bailed {
            return Frontier::dead();
        }

        let join = self.d.node(Part::Synthetic);
        let joined = match self.builder.close_branch(&tails, join) {
            Ok(f) => f,
            Err(_) => return self.bail(),
        };
        match &s.finally_block {
            Some(f) => self.block(f, joined),
            None => joined,
        }
    }
}
