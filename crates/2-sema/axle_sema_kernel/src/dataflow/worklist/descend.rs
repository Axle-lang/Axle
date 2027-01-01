//! One value per node, coming down: a node is asked again only when a value it reads fell.
//!
//! # Role
//!
//! A verdict that rests on other verdicts settles by asking again until nothing moves.
//! Asking every node at every round costs one whole round per link of a chain, and
//! nearly every one of those questions gets the answer it got before.
//! [`descend_worklist`] takes what each node reads, and asks it again when one of those fell.
//!
//! The start is an assumption and the end is a proof: each value left standing was answered
//! over the very values returned. A node that reads itself keeps what it assumed unless
//! something else it reads contradicts it, where a climb from the bottom would wait for its
//! own answer forever.
//!
//! Entry: the value assumed of each node, and what each node reads. Exit: the greatest values
//! at or below the assumed ones that every question confirms, or the refusal of a lattice
//! taller than it was said to be.
//!
//! Language-agnostic (L0, R-09): the value is the caller's, the nodes are positions, the
//! relation and the question are closures.

use std::collections::VecDeque;

use crate::error::defaults;

use super::spec::{FixpointSpec, GraphSize, Solved};

/// Lower each value of `assumed` until every question confirms what stands, asking `verdict`
/// for every node once, then again when a value it reads fell.
///
/// `reads(n)` names the nodes whose value `verdict(n, ..)` can look at. An answer above the
/// value a node already has changes nothing, so a value never goes back up.
///
/// # Cost
/// A value falls at most `lattice_height` times and each fall asks each reader at most once:
/// `nodes + lattice_height · edges` questions, whatever the shape of the graph. A lattice
/// taller than announced spends that budget and answers [`Solved::Capped`]: its values are
/// still assumptions, and no proof may read them.
///
/// # Which way an under-declared read runs
/// A node whose `reads` leaves one out is not asked again when that one falls, so it can
/// stay **higher** than it should: an unfounded proof. `reads` names every node the question
/// may look at; naming one that is not read costs one question. A read of a position outside
/// the table is ignored: no node stands there to fall.
pub fn descend_worklist<V, R, I, E>(
    assumed: Vec<V>,
    lattice_height: u32,
    reads: R,
    mut verdict: E,
) -> Solved<Vec<V>>
where
    V: Ord + Copy,
    R: Fn(usize) -> I,
    I: IntoIterator<Item = usize>,
    E: FnMut(usize, &[V]) -> V,
{
    let mut values = assumed;
    let readers = Readers::of(values.len(), reads);
    let budget = readers.budget(lattice_height);
    let mut waiting = Waiting::all(values.len());
    let mut rounds = 0;

    while let Some(node) = waiting.next() {
        if rounds == budget {
            return Solved::Capped {
                state: values,
                rounds,
                budget,
            };
        }
        rounds += 1;

        let answer = verdict(node, &values);
        if answer < values[node] {
            values[node] = answer;
            waiting.ask_again(&readers.of_node[node]);
        }
    }
    Solved::Converged {
        state: values,
        rounds,
    }
}

/// Per node, the nodes that read it.
struct Readers {
    of_node: Vec<Vec<usize>>,
    edges: usize,
}

impl Readers {
    /// Turn "what does `n` read" around, once: a fall is followed the other way.
    fn of<I: IntoIterator<Item = usize>>(nodes: usize, reads: impl Fn(usize) -> I) -> Self {
        let mut readers = Readers {
            of_node: vec![Vec::new(); nodes],
            edges: 0,
        };
        for reader in 0..nodes {
            for read in reads(reader) {
                if let Some(readers_of_it) = readers.of_node.get_mut(read) {
                    readers_of_it.push(reader);
                    readers.edges += 1;
                }
            }
        }
        readers
    }

    /// The questions a descent over a lattice of this height may ask.
    fn budget(&self, lattice_height: u32) -> u32 {
        let spec = FixpointSpec {
            lattice_height,
            latency_cap: None,
            widen_delay: defaults::WIDEN_DELAY,
        };
        spec.budget(GraphSize {
            nodes: self.of_node.len(),
            edges: self.edges,
        })
    }
}

/// The nodes still to ask, each at most once in the queue.
struct Waiting {
    queue: VecDeque<usize>,
    is_queued: Vec<bool>,
}

impl Waiting {
    fn all(nodes: usize) -> Self {
        Waiting {
            queue: (0..nodes).collect(),
            is_queued: vec![true; nodes],
        }
    }

    fn next(&mut self) -> Option<usize> {
        let node = self.queue.pop_front()?;
        self.is_queued[node] = false;
        Some(node)
    }

    fn ask_again(&mut self, nodes: &[usize]) {
        for &node in nodes {
            if !self.is_queued[node] {
                self.is_queued[node] = true;
                self.queue.push_back(node);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The height of the three-valued lattice `0 < 1 < 2` the tests descend.
    const HEIGHT: u32 = 2;
    const TOP: u8 = 2;

    /// Every directed graph on `NODES` nodes, as what each node reads.
    const NODES: usize = 3;

    fn all_graphs() -> impl Iterator<Item = Vec<Vec<usize>>> {
        const EDGES: usize = NODES * NODES;
        (0u32..1 << EDGES).map(|mask| {
            let is_read = |reader: usize, read: usize| mask & (1 << (reader * NODES + read)) != 0;
            (0..NODES)
                .map(|reader| (0..NODES).filter(|&read| is_read(reader, read)).collect())
                .collect()
        })
    }

    /// Every table of `NODES` values of the lattice.
    fn all_tables() -> impl Iterator<Item = Vec<u8>> {
        let values = 0..=TOP;
        values.flat_map(|a| (0..=TOP).flat_map(move |b| (0..=TOP).map(move |c| vec![a, b, c])))
    }

    /// The same descent by asking every node at every round. It is given no edge, so it cannot
    /// be wrong about one.
    fn asked_every_round(assumed: &[u8], verdict: impl Fn(usize, &[u8]) -> u8) -> Vec<u8> {
        let mut values = assumed.to_vec();
        loop {
            let before = values.clone();
            for (node, value) in values.iter_mut().enumerate() {
                *value = verdict(node, &before).min(*value);
            }
            if values == before {
                return values;
            }
        }
    }

    /// The weakest of what a node reads, and the top for a node that reads none: "every
    /// path hands back what its callee hands back".
    fn weakest_read(graph: &[Vec<usize>], node: usize, values: &[u8]) -> u8 {
        let read = graph[node].iter().map(|&read| values[read]);
        read.min().unwrap_or(TOP)
    }

    fn strongest_read(graph: &[Vec<usize>], node: usize, values: &[u8]) -> u8 {
        let read = graph[node].iter().map(|&read| values[read]);
        read.max().unwrap_or(0)
    }

    #[test]
    fn test_descend_worklist_over_every_three_node_graph_matches_asking_every_round() {
        for question in [weakest_read, strongest_read] {
            for graph in all_graphs() {
                for assumed in all_tables() {
                    let verdict = |node: usize, values: &[u8]| question(&graph, node, values);
                    let reads = |node: usize| graph[node].clone();
                    let settled = descend_worklist(assumed.clone(), HEIGHT, reads, verdict);
                    assert_eq!(
                        settled.trusted(),
                        Some(asked_every_round(&assumed, verdict)),
                        "graph={graph:?} assumed={assumed:?}"
                    );
                }
            }
        }
    }

    /// What a reader of the result relies on: asked once more, no node answers lower.
    #[test]
    fn test_descend_worklist_result_is_confirmed_by_every_question() {
        for graph in all_graphs() {
            for facts in all_tables() {
                let verdict = |node: usize, values: &[u8]| {
                    weakest_read(&graph, node, values).min(facts[node])
                };
                let reads = |node: usize| graph[node].clone();
                let settled = descend_worklist(vec![TOP; NODES], HEIGHT, reads, verdict);
                let values = settled
                    .trusted()
                    .expect("the lattice is as tall as announced");
                let confirmed = (0..NODES).all(|node| verdict(node, &values) >= values[node]);
                assert!(
                    confirmed,
                    "graph={graph:?} facts={facts:?} values={values:?}"
                );
            }
        }
    }

    /// The case the worklist exists for: `f0` returns `f1()`, which returns `f2()`, and so on,
    /// and the last one proves nothing. Every node is asked ahead of the one it reads, the
    /// order that costs a round per link.
    #[test]
    fn test_descend_worklist_along_a_chain_asks_once_per_node_and_once_per_link() {
        const LINKS: usize = 500;
        let next = |node: usize| (node < LINKS).then_some(node + 1);
        let settled = descend_worklist(vec![TOP; LINKS + 1], HEIGHT, next, |node, values| {
            next(node).map_or(0, |callee| values[callee])
        });
        let asked = settled.rounds() as usize;
        assert_eq!(settled.trusted(), Some(vec![0; LINKS + 1]));
        assert!(asked <= 2 * LINKS + 1, "{asked} questions");
    }

    /// Two nodes that only read each other keep what was assumed of them.
    #[test]
    fn test_descend_worklist_keeps_a_cycle_nothing_contradicts() {
        let other = |node: usize| [1 - node];
        let settled = descend_worklist(vec![TOP, TOP], HEIGHT, other, |node, values| {
            values[1 - node]
        });
        assert_eq!(settled.trusted(), Some(vec![TOP, TOP]));
    }

    /// One contradiction anywhere on a cycle reaches every node of it.
    #[test]
    fn test_descend_worklist_brings_a_whole_cycle_down_to_its_weakest_node() {
        const RING: usize = 5;
        let next = |node: usize| [(node + 1) % RING];
        for weak in 0..RING {
            for proven in 0..=TOP {
                let settled = descend_worklist(vec![TOP; RING], HEIGHT, next, |node, values| {
                    let read = values[(node + 1) % RING];
                    match node == weak {
                        true => proven.min(read),
                        false => read,
                    }
                });
                assert_eq!(settled.trusted(), Some(vec![proven; RING]), "weak={weak}");
            }
        }
    }

    #[test]
    fn test_descend_worklist_asks_a_node_that_reads_itself_until_it_settles() {
        let settled = descend_worklist(
            vec![TOP],
            HEIGHT,
            |_| [0],
            |_, values| values[0].saturating_sub(1),
        );
        assert_eq!(settled.trusted(), Some(vec![0]));
    }

    #[test]
    fn test_descend_worklist_never_raises_a_value() {
        let settled = descend_worklist(vec![0, 1], HEIGHT, |_| [], |_, _| TOP);
        assert_eq!(settled.trusted(), Some(vec![0, 1]));
    }

    /// The error case: a value that falls more often than the lattice was said to allow.
    #[test]
    fn test_descend_worklist_refuses_a_lattice_taller_than_announced() {
        let settled = descend_worklist(vec![1000u32], HEIGHT, |_| [0], |_, values| values[0] - 1);
        assert!(matches!(settled, Solved::Capped { .. }), "{settled:?}");
        assert_eq!(settled.trusted(), None);
    }

    /// A read left out keeps the node high, the direction a proof cannot bear: `reads` must
    /// name everything the question looks at.
    #[test]
    fn test_descend_worklist_with_an_undeclared_read_stays_higher() {
        let copies_the_next = |node: usize, values: &[u8]| values.get(node + 1).copied();
        let verdict = |node: usize, values: &[u8]| copies_the_next(node, values).unwrap_or(0);
        let declared = descend_worklist(vec![TOP, TOP], HEIGHT, |node| [node + 1], verdict);
        let left_out = descend_worklist(vec![TOP, TOP], HEIGHT, |_| [], verdict);
        assert_eq!(declared.trusted(), Some(vec![0, 0]));
        assert_eq!(left_out.trusted(), Some(vec![TOP, 0]));
    }

    #[test]
    fn test_descend_worklist_over_no_node_asks_nothing() {
        let settled = descend_worklist(Vec::<u8>::new(), HEIGHT, |_| [0], |_, _| 0);
        assert_eq!(settled.rounds(), 0);
        assert_eq!(settled.trusted(), Some(Vec::new()));
    }

    /// Two callers of one function wait once each, however many times they call it.
    #[test]
    fn test_descend_worklist_asks_a_reader_once_for_a_value_read_twice() {
        let reads = |node: usize| match node {
            0 => vec![1, 1, 1],
            _ => Vec::new(),
        };
        let settled = descend_worklist(vec![TOP, TOP], HEIGHT, reads, |node, values| match node {
            0 => values[1],
            _ => 0,
        });
        assert_eq!(settled.rounds(), 3);
        assert_eq!(settled.trusted(), Some(vec![0, 0]));
    }
}
