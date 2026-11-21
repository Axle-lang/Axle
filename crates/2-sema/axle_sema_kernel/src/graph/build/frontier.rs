//! The frontier — the set of nodes control can be at after a construct, and
//! the one piece of bookkeeping a structured lowering threads through every
//! statement it walks.
//!
//! # Role
//!
//! A structured builder consumes an incoming frontier and returns the one that
//! follows: a statement returns the node it just pushed, a branch returns the
//! union of its arms, a terminator returns nothing. The next construct's
//! predecessors *are* the frontier it was handed, so getting a frontier wrong
//! is getting an edge wrong.
//!
//! # "Empty" is two different facts, and they must not be one type
//!
//! A frontier with no nodes means either *this is the start of a body* (control
//! arrives from outside the graph) or *nothing reaches here* (the code is dead).
//!
//! They wire to opposite things: a node pushed from the first legitimately has
//! no predecessors and every forward solver seeds it with the function's entry
//! state, while a node pushed from the second would inherit that same entry
//! seed on a path no execution takes — the analysis would assert the function's
//! entry facts in unreachable code and carry them forward.
//!
//! So reachability is carried alongside the node list.
//! [`Frontier::entry`] is reached and empty; [`Frontier::dead`] is neither. A
//! builder mints **no node** from a dead frontier, which is what makes
//! "a node with no predecessors is the entry" a true reading rather than a
//! convention.
//!
//! # Invariant on returned frontiers
//!
//! [`Frontier::entry`] is the incoming frontier of a body's *first* construct
//! and nothing else. Every frontier a builder hands back is either dead or
//! holds at least one node, so [`Frontier::union`] never has to decide what an
//! empty-but-reached arm would contribute.
//!
//! Language-agnostic (L0, R-09): a frontier holds bare `usize` node indices.

/// The nodes control can be at, plus whether control reaches here at all.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frontier {
    /// The nodes, deduplicated, in first-seen order so a predecessor list is
    /// reproducible build to build.
    nodes: Vec<usize>,
    /// Whether any path arrives here. `false` is dead code.
    reached: bool,
    /// Whether control also arrives from outside the graph. Survives a union, so
    /// a join of the entry and a node still seeds a must-analysis with the entry
    /// facts.
    from_entry: bool,
}

impl Default for Frontier {
    /// The dead frontier — the safe default, since a frontier nobody set is a
    /// frontier no path was shown to reach.
    fn default() -> Self {
        Frontier::dead()
    }
}

impl Frontier {
    /// The frontier before a body's first construct: control arrives from
    /// outside the graph, so there is no predecessor node to name.
    ///
    /// A node pushed from this frontier has an empty predecessor list, which is
    /// exactly what [`crate::dataflow::forward_dataflow_widened`] reads as "seed this
    /// node with the entry state".
    pub fn entry() -> Self {
        Frontier {
            nodes: Vec::new(),
            reached: true,
            from_entry: true,
        }
    }

    /// The frontier of unreachable code: no path arrives, so no node may be
    /// minted from it.
    pub fn dead() -> Self {
        Frontier {
            nodes: Vec::new(),
            reached: false,
            from_entry: false,
        }
    }

    /// The frontier reduced to a single node — what a statement returns.
    pub fn at(node: usize) -> Self {
        Frontier {
            nodes: vec![node],
            reached: true,
            from_entry: false,
        }
    }

    /// The union of several frontiers — the arms of a branch meeting at a join.
    ///
    /// Reached when any part is; the node lists are concatenated and
    /// deduplicated in first-seen order. A dead part contributes nothing, which
    /// is why `if (c) { return; } else { s }` leaves the join with the single
    /// predecessor it genuinely has.
    pub fn union(parts: &[Frontier]) -> Self {
        let mut nodes: Vec<usize> = Vec::new();
        let mut reached = false;
        let mut from_entry = false;
        for part in parts {
            reached |= part.reached;
            from_entry |= part.from_entry;
            for &n in &part.nodes {
                if !nodes.contains(&n) {
                    nodes.push(n);
                }
            }
        }
        Frontier {
            nodes,
            reached,
            from_entry,
        }
    }

    /// Whether control arrives from outside the graph on some path into this
    /// frontier, even when it also names nodes.
    pub fn arrives_from_entry(&self) -> bool {
        self.from_entry
    }

    /// `true` when no path arrives here — the caller's cue that the construct
    /// it is about to build is unreachable.
    pub fn is_dead(&self) -> bool {
        !self.reached
    }

    /// The nodes, for a caller that records them as graph exits or inspects the
    /// shape it built.
    pub fn nodes(&self) -> &[usize] {
        &self.nodes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_entry_is_reached_although_it_names_no_node() {
        // The distinction the whole type exists for: a body's first construct
        // has no predecessor node, yet control does reach it.
        let f = Frontier::entry();
        assert!(!f.is_dead(), "control reaches a body's first construct");
        assert!(f.nodes().is_empty());
    }

    #[test]
    fn test_dead_is_not_reached_and_names_no_node() {
        let f = Frontier::dead();
        assert!(f.is_dead());
        assert!(f.nodes().is_empty());
    }

    #[test]
    fn test_default_is_dead_so_an_unset_frontier_mints_nothing() {
        assert_eq!(Frontier::default(), Frontier::dead());
        assert_ne!(
            Frontier::default(),
            Frontier::entry(),
            "defaulting to the entry frontier would seed unreachable code with \
             the function's entry facts"
        );
    }

    #[test]
    fn test_union_deduplicates_in_first_seen_order() {
        let u = Frontier::union(&[Frontier::at(3), Frontier::at(1), Frontier::at(3)]);
        assert_eq!(u.nodes(), &[3, 1], "reproducible order, no repeat");
        assert!(!u.is_dead());
    }

    #[test]
    fn test_union_of_a_live_and_a_dead_arm_keeps_only_the_live_predecessor() {
        // `if (c) { return; } else { s }` — the join has one real predecessor,
        // and claiming a second would invent a path.
        let u = Frontier::union(&[Frontier::dead(), Frontier::at(7)]);
        assert_eq!(u.nodes(), &[7]);
        assert!(!u.is_dead());
    }

    /// Reddens if `union` drops the entry arrival: the merged frontier would
    /// report no entry and a join minted from it would not be seeded.
    #[test]
    fn test_union_of_the_entry_and_a_node_keeps_the_entry_arrival() {
        let u = Frontier::union(&[Frontier::entry(), Frontier::at(7)]);
        assert_eq!(u.nodes(), &[7]);
        assert!(u.arrives_from_entry());
        assert!(!Frontier::union(&[Frontier::at(7)]).arrives_from_entry());
    }

    #[test]
    fn test_union_of_only_dead_arms_stays_dead() {
        // `if (c) { return; } else { return; }` — nothing follows.
        let u = Frontier::union(&[Frontier::dead(), Frontier::dead()]);
        assert!(u.is_dead());
        assert!(u.nodes().is_empty());
    }

    #[test]
    fn test_union_of_nothing_is_dead() {
        // A match with no arms reaches nothing.
        assert!(Frontier::union(&[]).is_dead());
    }

    /// The reached flag is an "any" over the parts, so a dead arm listed after a
    /// reached one must not clear it.
    #[test]
    fn test_union_of_the_entry_and_a_dead_arm_stays_reached() {
        let u = Frontier::union(&[Frontier::entry(), Frontier::dead()]);
        assert!(!u.is_dead());
        assert!(u.nodes().is_empty(), "the entry names no node");
    }
}
