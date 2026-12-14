//! The one question "is this loop too short to vectorise?", asked of every
//! kind of evidence about an iteration count.
//!
//! Entry: a floor in iterations and what is known of the count. Exit: a yes or
//! no that every caller reads — the engine's lane choice, the `loop_unroll`
//! directive ladder and the `short_trip` refinement — so "too small to
//! vectorise" cannot mean three things.

/// What a caller proved about how many times a loop runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TripEvidence {
    /// The loop runs exactly this many times.
    Exact(u64),
    /// The loop runs at most this many times; it may run fewer.
    Ceiling(u64),
}

impl TripEvidence {
    /// Whether the loop is proven too short for a vector rewrite to pay.
    ///
    /// An exact count is short when it is strictly below the floor: a loop that
    /// runs exactly the floor is long enough. A ceiling is short when it is at or
    /// below the floor: the loop can reach the floor only on its longest run and
    /// mostly runs fewer, so at the ceiling the vector body would run once and be
    /// followed by its scalar epilogue.
    pub fn is_below_floor(self, floor: u64) -> bool {
        match self {
            TripEvidence::Exact(count) => count < floor,
            TripEvidence::Ceiling(count) => count <= floor,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FLOOR: u64 = 8;

    #[test]
    fn test_is_below_floor_exact_edge_is_strict() {
        assert!(TripEvidence::Exact(FLOOR - 1).is_below_floor(FLOOR));
        assert!(!TripEvidence::Exact(FLOOR).is_below_floor(FLOOR));
        assert!(!TripEvidence::Exact(FLOOR + 1).is_below_floor(FLOOR));
    }

    #[test]
    fn test_is_below_floor_ceiling_edge_is_inclusive() {
        assert!(TripEvidence::Ceiling(FLOOR - 1).is_below_floor(FLOOR));
        assert!(TripEvidence::Ceiling(FLOOR).is_below_floor(FLOOR));
        assert!(!TripEvidence::Ceiling(FLOOR + 1).is_below_floor(FLOOR));
    }
}
