//! The pinned merge, shared by the solve and by the reader of its result.
//!
//! The solve meets the out-states of a merge node's predecessors through
//! [`meet_states_closing`], which first pins each `index − bound` relation so a
//! bound held in two different spellings (`smallest = l` on one path,
//! `smallest = r` on the other) survives the sparse join. A statement that
//! follows a branch is its own merge node, so the state an access reads there is
//! that same meet: a plain intersection would drop the relation the solve had
//! just materialised, and the access would keep a guard its own fixpoint proves.
//!
//! Entry: a [`MergePins`] per function and the converged out-states. Exit: the
//! state entering a node. Pinning only materialises bounds a predecessor's state
//! already entails, so the result is never tighter than the true meet.

use axle_sema_kernel::dataflow::in_state as kernel_in_state;
use axle_sema_kernel::dataflow::lattice::Lifted;
use axle_sema_kernel::relational::Dbc;

use super::flow::{meet_states_closing, NodeFacts};
use crate::hir_analyses::relational::graph::cfg::Cfg;

/// The two key sets a merge pins one against the other: the counter-carried
/// index bindings and the length / size terms they are bounded by.
pub(crate) struct MergePins {
    /// Bare-binding keys that face a bound, closed under counter arithmetic.
    pub(crate) index: Vec<u32>,
    /// Every length flavour (`Len`, `FieldLen`, `ContainerSize`, …).
    pub(crate) bound: Vec<u32>,
}

impl MergePins {
    /// The pin sets of one function. Both are empty for a bound-free function,
    /// which makes the merge degrade to the plain intersection.
    pub(crate) fn of(scan: &Cfg) -> Self {
        let bound = scan.keys.bound_keys();
        let index = if bound.is_empty() {
            Vec::new()
        } else {
            scan.index_keys()
        };
        Self { index, bound }
    }
}

/// The in-state at `node` (facts entering it, before its own transfer): the
/// meet of predecessor out-states, or the entry seed for a no-predecessor node.
///
/// A real merge (two or more predecessors) is met exactly as the solve met it,
/// so a read at a merge node sees the relations the solve pinned there.
pub(crate) fn in_state(
    preds: &[Vec<usize>],
    out: &[NodeFacts],
    entry: &Dbc,
    node: usize,
    pins: &MergePins,
) -> NodeFacts {
    match preds.get(node).map(Vec::as_slice) {
        Some(incoming) if incoming.len() > 1 => {
            let states: Vec<&NodeFacts> = incoming.iter().filter_map(|&p| out.get(p)).collect();
            meet_states_closing(&states, &pins.index, &pins.bound)
        }
        _ => kernel_in_state(preds, out, &Lifted::Facts(entry.clone()), node),
    }
}

#[cfg(test)]
mod tests {
    use axle_sema_kernel::dataflow::meet_all;
    use axle_sema_kernel::relational::{query_diff, tighten, DiffKey};

    use super::*;

    const HOPS: u32 = 4;
    const SMALLEST: u32 = 1;
    const LEFT: u32 = 2;
    const RIGHT: u32 = 3;
    const LIMIT: u32 = 4;
    const SIZE: u32 = 5;
    const THEN_ARM: usize = 0;
    const ELSE_ARM: usize = 1;
    const JOIN: usize = 2;

    fn edge(d: &mut Dbc, hi: u32, lo: u32, c: i128) {
        tighten(d, DiffKey { hi, lo }, c);
    }

    fn equal(d: &mut Dbc, a: u32, b: u32) {
        edge(d, a, b, 0);
        edge(d, b, a, 0);
    }

    /// `left < limit <= size - 1`, the else arm's `smallest = left`.
    fn else_arm() -> NodeFacts {
        let mut d = Dbc::new();
        equal(&mut d, SMALLEST, LEFT);
        edge(&mut d, LEFT, LIMIT, -1);
        edge(&mut d, LIMIT, SIZE, -1);
        Lifted::Facts(d)
    }

    /// The then arm's `smallest = right`, with `right - limit <= right_gap`.
    fn then_arm(right_gap: i128) -> NodeFacts {
        let mut d = Dbc::new();
        equal(&mut d, SMALLEST, RIGHT);
        edge(&mut d, RIGHT, LIMIT, right_gap);
        edge(&mut d, LIMIT, SIZE, -1);
        Lifted::Facts(d)
    }

    fn pins() -> MergePins {
        MergePins {
            index: vec![SMALLEST],
            bound: vec![SIZE],
        }
    }

    fn merged(then_arm: NodeFacts) -> Dbc {
        let preds = vec![vec![], vec![], vec![THEN_ARM, ELSE_ARM]];
        let out = vec![then_arm, else_arm(), Lifted::Unreached];
        match in_state(&preds, &out, &Dbc::new(), JOIN, &pins()) {
            Lifted::Facts(d) => d,
            Lifted::Unreached => Dbc::new(),
        }
    }

    #[test]
    fn test_in_state_join_keeps_bound_held_on_both_arms() {
        let d = merged(then_arm(-1));
        assert!(query_diff(&d, SMALLEST, SIZE, HOPS) <= -2);
    }

    #[test]
    fn test_in_state_join_drops_bound_one_arm_does_not_hold() {
        let d = merged(then_arm(0));
        assert!(query_diff(&d, SMALLEST, SIZE, HOPS) <= -1);
        assert!(query_diff(&d, SMALLEST, SIZE, HOPS) > -2);
    }

    #[test]
    fn test_in_state_plain_meet_loses_what_the_pinned_one_keeps() {
        let plain = [then_arm(-1), else_arm()];
        let refs: Vec<&NodeFacts> = plain.iter().collect();
        let Lifted::Facts(d) = meet_all::<NodeFacts, &NodeFacts>(&refs) else {
            panic!("both arms are reached");
        };
        assert!(query_diff(&d, SMALLEST, SIZE, HOPS) > -2);
    }
}
