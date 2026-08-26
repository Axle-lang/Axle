//! One `.unwrap()` per shape rustfmt actually produces.

use std::collections::HashMap;

/// Same-line, the shape a grep written by hand expects.
pub fn direct(map: &HashMap<u32, u32>) -> u32 {
    *map.get(&0).unwrap()
}

/// The shape rustfmt produces once the chain is long enough to split — the
/// `.unwrap()` lands on its own line, with the receiver two lines above.
pub fn split(map: &HashMap<u32, u32>) -> u32 {
    map.iter()
        .filter(|(k, _)| **k > 0)
        .map(|(_, v)| *v)
        .max()
        .unwrap()
}
