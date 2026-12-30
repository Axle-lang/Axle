//! How long a binding that names the object in an array slot stays live,
//! against the code that runs while it does.
//!
//! [`ReadPolicy::NonEscapingBinding`](super::reclaim_proof::ReadPolicy) admits
//! `let c = arr[i]` as a borrow that dies with the call. That holds only while
//! nothing runs between the read and the binding's last use: a call in between
//! can store into the same place, and the store releases the object `c` still
//! names.
//!
//! Entry: a function body, the bindings the scan admits, and one tick per
//! appearance of a local as the walk passes it. Exit: for a node that runs code,
//! the places whose object a binding still names afterwards.
//!
//! The last appearance in source order is not always the last use. A loop reads
//! a binding declared before it again on the next iteration, and a `defer`
//! block reads it on the way out, after every statement written below it, so
//! both keep the binding live past the appearance that would end its range.
//!
//! Which way it errs: a binding with an appearance the walk never reaches stays
//! live for good, and any call, construction, release or task-runtime entry in
//! its range refuses the place. That is a leak at the store, never a release of
//! an object a binding still reads.

use std::collections::HashMap;

use axle_hir_core::ids::LocalId;

use axle_hir::expr::{HirExpr, HirExprKind, NodeEffect};
use axle_hir::program::HirFunction;
use axle_hir::visitor::{walk_hir_expr, walk_hir_function, HirVisit};

use super::reclaim_proof::Place;

/// The admitted bindings of one body and how far the walk has got through each.
#[derive(Default)]
pub(super) struct BindingLife {
    /// Appearances of each local in the body, counted before the walk.
    appearances: HashMap<LocalId, u32>,
    /// The bindings admitted so far.
    bound: HashMap<LocalId, BoundRead>,
    /// How many loops enclose the walk's current position.
    loop_depth: u32,
}

/// One admitted binding: the place it was read from, the appearances passed and
/// what keeps it live beyond them.
struct BoundRead {
    place: Place,
    passed: u32,
    pin: Pin,
}

/// What keeps a binding live past its last appearance in source order.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Pin {
    /// Nothing: it is live while an appearance remains.
    Unpinned,
    /// A loop at this depth encloses it and still has appearances to reach: the
    /// next iteration reads it again.
    Loop { depth: u32 },
    /// A deferred block reads it on the way out of the body.
    Body,
}

/// Counts the appearances of every local as an expression.
struct Appearances {
    counts: HashMap<LocalId, u32>,
}

impl HirVisit for Appearances {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Local(id) = &expr.kind {
            *self.counts.entry(*id).or_default() += 1;
        }
        walk_hir_expr(self, expr);
    }
}

impl BindingLife {
    /// The appearance counts of `f`, with no binding admitted yet.
    pub(super) fn of(f: &HirFunction) -> Self {
        let mut appearances = Appearances {
            counts: HashMap::new(),
        };
        walk_hir_function(&mut appearances, f);
        Self {
            appearances: appearances.counts,
            bound: HashMap::new(),
            loop_depth: 0,
        }
    }

    /// `local` was read from `place` and cannot escape the frame.
    pub(super) fn admit(&mut self, local: LocalId, place: Place) {
        let read = BoundRead {
            place,
            passed: 0,
            pin: Pin::Unpinned,
        };
        self.bound.insert(local, read);
    }

    /// The walk passed one appearance of `local`.
    pub(super) fn pass(&mut self, local: LocalId) {
        if let Some(read) = self.bound.get_mut(&local) {
            read.passed += 1;
        }
    }

    /// The walk entered a loop: every binding declared before it that the walk
    /// still has an appearance to reach is read again on the next iteration.
    pub(super) fn enter_loop(&mut self) {
        self.loop_depth += 1;
        let depth = self.loop_depth;
        for (local, read) in &mut self.bound {
            let remaining = read.passed < self.appearances.get(local).copied().unwrap_or(0);
            if remaining && read.pin == Pin::Unpinned {
                read.pin = Pin::Loop { depth };
            }
        }
    }

    /// The walk left a loop: the bindings it pinned are live by appearances again.
    pub(super) fn exit_loop(&mut self) {
        let depth = self.loop_depth;
        for read in self.bound.values_mut() {
            if read.pin == (Pin::Loop { depth }) {
                read.pin = Pin::Unpinned;
            }
        }
        self.loop_depth = depth.saturating_sub(1);
    }

    /// The walk met a deferred block, which runs after everything below it.
    pub(super) fn pin_to_body_end(&mut self) {
        for read in self.bound.values_mut() {
            read.pin = Pin::Body;
        }
    }

    /// The places whose object a live binding still names once `expr` has run.
    ///
    /// Empty unless `expr` runs code; the children of `expr` must already have
    /// been walked, so a binding passed as an argument is dead by then.
    pub(super) fn named_after(&self, expr: &HirExpr) -> Vec<Place> {
        if !runs_code(&expr.kind.effect()) {
            return Vec::new();
        }
        self.bound
            .iter()
            .filter(|(local, read)| {
                let remaining = read.passed < self.appearances.get(*local).copied().unwrap_or(0);
                remaining || read.pin != Pin::Unpinned
            })
            .map(|(_, read)| read.place)
            .collect()
    }
}

/// `true` when evaluating the node hands control to code that can store
/// anywhere.
fn runs_code(effect: &NodeEffect<'_>) -> bool {
    match effect {
        NodeEffect::Call(_)
        | NodeEffect::Construct
        | NodeEffect::Release
        | NodeEffect::TaskRuntime => true,
        NodeEffect::ReadIndirect
        | NodeEffect::ReadField
        | NodeEffect::Write
        | NodeEffect::AddressOf(_)
        | NodeEffect::Pure => false,
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId};
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::{HirCallExpr, HirCallTarget};

    use super::*;

    const BINDING: LocalId = LocalId::new(7);
    const SLOT: Place = Place::Local(LocalId::new(9));

    fn node(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(1), Span::dummy(), HirType::I64, kind)
    }

    fn call() -> HirExpr {
        node(HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Function(FunctionId::new(0)),
            args: Vec::new(),
            callee_span: Span::dummy(),
            effect: Default::default(),
        }))
    }

    /// A body in which `BINDING` appears `appearances` times, already admitted.
    fn life(appearances: u32) -> BindingLife {
        let mut life = BindingLife {
            appearances: HashMap::from([(BINDING, appearances)]),
            ..BindingLife::default()
        };
        life.admit(BINDING, SLOT);
        life
    }

    /// A call that runs while an appearance of the binding remains can store
    /// into the slot it names; one that runs after the last appearance cannot.
    #[test]
    fn test_named_after_a_call_while_an_appearance_remains() {
        let mut life = life(2);
        life.pass(BINDING);
        assert_eq!(life.named_after(&call()), vec![SLOT]);
        life.pass(BINDING);
        assert!(life.named_after(&call()).is_empty());
    }

    /// Reading a name does no work, so it never reaches the slot.
    #[test]
    fn test_named_after_a_node_that_runs_no_code_is_empty() {
        let life = life(2);
        let read = node(HirExprKind::Local(BINDING));
        assert!(life.named_after(&read).is_empty());
    }

    /// A binding declared before a loop is read again on the next iteration, so
    /// a call below its last appearance in the body still runs while it is live.
    #[test]
    fn test_loop_keeps_a_binding_live_past_its_last_appearance() {
        let mut life = life(1);
        life.enter_loop();
        life.pass(BINDING);
        assert_eq!(life.named_after(&call()), vec![SLOT]);
        life.exit_loop();
        assert!(life.named_after(&call()).is_empty());
    }

    /// An inner loop leaves the pin of the outer one in place.
    #[test]
    fn test_inner_loop_exit_keeps_the_outer_loop_pin() {
        let mut life = life(1);
        life.enter_loop();
        life.enter_loop();
        life.pass(BINDING);
        life.exit_loop();
        assert_eq!(life.named_after(&call()), vec![SLOT]);
        life.exit_loop();
        assert!(life.named_after(&call()).is_empty());
    }

    /// A binding with no appearance left is not read by the next iteration.
    #[test]
    fn test_loop_does_not_pin_a_binding_already_dead() {
        let mut life = life(1);
        life.pass(BINDING);
        life.enter_loop();
        assert!(life.named_after(&call()).is_empty());
    }

    /// A deferred block reads the binding after every statement below it.
    #[test]
    fn test_defer_keeps_a_binding_live_to_the_end_of_the_body() {
        let mut life = life(1);
        life.pass(BINDING);
        life.pin_to_body_end();
        assert_eq!(life.named_after(&call()), vec![SLOT]);
    }
}
