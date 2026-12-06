//! Laying a store out as a [`Graph`]: number its endpoints in key order, then
//! bucket its edges by source node.
//!
//! Entry: any [`Dbc`]. Exit: a graph whose answers depend on the store's edges
//! alone, never on the order they were inserted in.

use crate::relational::{Dbc, DiffKey};

use super::Graph;

/// Below this key, endpoints are numbered through a table indexed by key; at or
/// above it, through a sorted search. Only the cost of the layout depends on it,
/// never the graph built.
const DENSE_KEY_LIMIT: usize = 4096;

/// What the table holds for a key the store never names. Never read: a lookup
/// is only made for an endpoint of a stored edge.
const UNNAMED: usize = usize::MAX;

impl Graph {
    /// Lay out `dbc`'s edges as out-edge lists.
    pub fn of(dbc: &Dbc) -> Self {
        let numbering = Numbering::of(dbc);
        let offsets = numbering.out_edge_offsets(dbc);
        let edge_count = offsets[numbering.keys.len()];
        let mut targets = vec![0usize; edge_count];
        let mut weights = vec![0i128; edge_count];
        let mut next_slot = offsets.clone();
        for (edge, bound) in dbc.iter() {
            let Some((source, target)) = numbering.endpoints_of(edge) else {
                continue;
            };
            let slot = next_slot[source];
            targets[slot] = target;
            weights[slot] = bound.limit;
            next_slot[source] += 1;
        }
        Graph {
            nodes: numbering.keys,
            offsets,
            targets,
            weights,
            added: Vec::new(),
        }
    }
}

/// The store's endpoints, numbered in ascending key order.
struct Numbering {
    /// Node index → key, ascending.
    keys: Vec<u32>,
    lookup: Lookup,
}

/// How a key is turned back into its node index.
enum Lookup {
    /// Key → node index. Keys are interned densely from zero, so this is the
    /// common case.
    Table(Vec<usize>),
    /// A binary search of the sorted keys, for a sparse key space.
    Search,
}

impl Numbering {
    fn of(dbc: &Dbc) -> Self {
        let max_key = dbc
            .iter()
            .map(|(edge, _)| edge.lo.max(edge.hi))
            .max()
            .unwrap_or(0) as usize;
        if max_key < DENSE_KEY_LIMIT {
            Self::through_a_table(dbc, max_key)
        } else {
            Self::through_a_search(dbc)
        }
    }

    fn through_a_table(dbc: &Dbc, max_key: usize) -> Self {
        let mut is_named = vec![false; max_key + 1];
        for (edge, _) in dbc.iter() {
            is_named[edge.lo as usize] = true;
            is_named[edge.hi as usize] = true;
        }
        let mut keys = Vec::new();
        let mut table = vec![UNNAMED; max_key + 1];
        for (key, _) in is_named.iter().enumerate().filter(|(_, &named)| named) {
            table[key] = keys.len();
            keys.push(key as u32);
        }
        Numbering {
            keys,
            lookup: Lookup::Table(table),
        }
    }

    fn through_a_search(dbc: &Dbc) -> Self {
        let mut keys: Vec<u32> = dbc
            .iter()
            .flat_map(|(edge, _)| [edge.lo, edge.hi])
            .collect();
        keys.sort_unstable();
        keys.dedup();
        Numbering {
            keys,
            lookup: Lookup::Search,
        }
    }

    /// The node index of `key`, or `None` for a key the store never named, which
    /// a walk reads as unreachable.
    fn node_of(&self, key: u32) -> Option<usize> {
        match &self.lookup {
            Lookup::Table(table) => table
                .get(key as usize)
                .copied()
                .filter(|&node| node != UNNAMED),
            Lookup::Search => self.keys.binary_search(&key).ok(),
        }
    }

    /// The `(source, target)` nodes of a stored edge; every stored edge's
    /// endpoints were numbered, so `None` is a layout that cannot occur and the
    /// edge is left out rather than guessed at.
    fn endpoints_of(&self, edge: &DiffKey) -> Option<(usize, usize)> {
        Some((self.node_of(edge.lo)?, self.node_of(edge.hi)?))
    }

    /// Where each node's out-edges start: `offsets[node]..offsets[node + 1]`.
    fn out_edge_offsets(&self, dbc: &Dbc) -> Vec<usize> {
        let node_count = self.keys.len();
        let mut offsets = vec![0usize; node_count + 1];
        for (edge, _) in dbc.iter() {
            if let Some((source, _)) = self.endpoints_of(edge) {
                offsets[source + 1] += 1;
            }
        }
        for node in 0..node_count {
            offsets[node + 1] += offsets[node];
        }
        offsets
    }
}

#[cfg(test)]
mod tests {
    use crate::relational::MaxBound;

    use super::*;

    fn store_of(keys: &[(u32, u32)]) -> Dbc {
        let mut dbc = Dbc::new();
        for &(hi, lo) in keys {
            dbc.set(DiffKey::new(hi, lo), MaxBound { limit: 0 });
        }
        dbc
    }

    #[test]
    fn test_node_of_a_key_the_store_never_named_is_none_in_both_lookups() {
        // Reddens if either lookup answers for a stranger: the dense table's
        // `UNNAMED` slot or a search miss must answer `None`, never a bogus index.
        let dense = Numbering::of(&store_of(&[(1, 2)]));
        assert!(matches!(dense.lookup, Lookup::Table(_)));
        let sparse = Numbering::of(&store_of(&[(DENSE_KEY_LIMIT as u32 + 1, 2)]));
        assert!(matches!(sparse.lookup, Lookup::Search));
        for numbering in [dense, sparse] {
            assert!(numbering.node_of(0).is_none());
            assert!(numbering.node_of(u32::MAX).is_none());
            assert!(numbering.node_of(2).is_some());
        }
    }
}
