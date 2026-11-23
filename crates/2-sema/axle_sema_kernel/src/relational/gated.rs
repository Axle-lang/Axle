//! Premise-gated transfers — the bound a recognised shape proves only once the
//! state proves its premise.
//!
//! A masked index, a quotient, an extremum, a clamp and a capacity grow each
//! prove a difference bound, but only under a condition on their operands that
//! a syntactic recognition cannot see: `x & m` lies in `[0, m]` only for
//! `m ≥ 0`, a quotient is below its dividend only for a non-negative dividend.
//! The premise is read off the solved state at the node, and a transfer whose
//! premise is unproven adds nothing, so the access keeps its check.
//!
//! Entry: a store and the keys the caller recognised. Exit: the store with the
//! proven edges tightened in, and a [`Gate`] saying whether the premise held.
//! [`grown_edges`] reads only, returning the edges for the caller to re-assert
//! after its kills.
//!
//! Language-agnostic (L0, R-09): the keys are the caller's, and which shape is a
//! mask or a clamp is the caller's recognition. [`super::scale_bound`] is the
//! same kind of transfer for an affine scaling.

use crate::relational::{
    query_diff, tighten, CoincidentKeys, Dbc, DiffKey, MaxBound, SENTINEL_KEY,
};

/// Whether a gated transfer's premise held, so its edges were stored.
#[must_use]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Gate {
    /// The premise held; the edges are now in the store.
    Applied,
    /// The state does not prove the premise; nothing was stored.
    PremiseUnproven,
    /// An offset of the recognised shape does not fit the arithmetic the
    /// premise needs; nothing was stored.
    OffsetOverflow,
    /// The result is stored over one of its own operands (`i = i / 2 - 1`): the
    /// edges would relate a key to itself, and a negative one is a contradiction
    /// that proves everything. Nothing was stored.
    TargetIsOperand,
}

/// Which extremum a selection or an outer clamp call computes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Extremum {
    /// Below both operands.
    Min,
    /// Above both operands.
    Max,
}

/// A clamp `target = max(min(.., operand + operand_offset), bound + bound_offset)`
/// (outer [`Extremum::Max`]) or its `min(max(..))` mirror (outer
/// [`Extremum::Min`]), as the keys of `X = operand + operand_offset` and of
/// `B = bound + bound_offset`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Clamp {
    /// The key of the clamp's result.
    pub target: u32,
    /// The key of `X`'s term.
    pub operand: u32,
    /// The constant offset of `X`.
    pub operand_offset: i128,
    /// The key of `B`'s term.
    pub bound: u32,
    /// The constant offset of `B`.
    pub bound_offset: i128,
    /// The extremum the outer call takes.
    pub outer: Extremum,
}

/// Whether the state proves `key ≥ floor`, read as `κ0 − key ≤ −floor`.
fn proves_at_least(dbc: &Dbc, key: u32, floor: i128, max_hops: u32) -> bool {
    query_diff(dbc, SENTINEL_KEY, key, max_hops) <= -floor
}

/// `slot = x & mask` lies in `[0, mask]` whatever `x` is, once `mask ≥ 0`: an
/// AND only clears bits.
pub fn bound_mask(dbc: &mut Dbc, slot: u32, mask: u32, max_hops: u32) -> Gate {
    if let Err(refusal) = CoincidentKeys::check(slot, mask) {
        return refusal.into();
    }
    if !proves_at_least(dbc, mask, 0, max_hops) {
        return Gate::PremiseUnproven;
    }
    tighten(dbc, DiffKey::new(slot, mask), 0);
    tighten(dbc, DiffKey::new(SENTINEL_KEY, slot), 0);
    Gate::Applied
}

/// `target = (base + offset) / k` (`k ≥ 1`) lies in `[0, base + offset]` once the
/// dividend is non-negative. Division truncates toward zero, so a negative
/// dividend gives `q / k ≥ q` and the upper bound would be false.
pub fn bound_quotient(dbc: &mut Dbc, target: u32, base: u32, offset: i128, max_hops: u32) -> Gate {
    if let Err(refusal) = CoincidentKeys::check(target, base) {
        return refusal.into();
    }
    let Some(floor) = offset.checked_neg() else {
        return Gate::OffsetOverflow;
    };
    if !proves_at_least(dbc, base, floor, max_hops) {
        return Gate::PremiseUnproven;
    }
    tighten(dbc, DiffKey::new(target, base), offset);
    tighten(dbc, DiffKey::new(SENTINEL_KEY, target), 0);
    Gate::Applied
}

/// `target = a < b ? a : b` (or its maximum mirror) is `≥ 0` once **both** arms
/// are: the extremum is whichever arm the comparison picks, so one non-negative
/// arm would be a claim about a value the selection may never take.
pub fn floor_extremum(
    dbc: &mut Dbc,
    target: u32,
    then_arm: u32,
    else_arm: u32,
    max_hops: u32,
) -> Gate {
    if !proves_at_least(dbc, then_arm, 0, max_hops) || !proves_at_least(dbc, else_arm, 0, max_hops)
    {
        return Gate::PremiseUnproven;
    }
    tighten(dbc, DiffKey::new(SENTINEL_KEY, target), 0);
    Gate::Applied
}

/// The half of a clamp the outer call does not give unconditionally:
/// `max(min(v, X), B) ≤ X` once `B ≤ X`, and `min(max(v, X), B) ≥ X` once
/// `X ≤ B`. Bounds the state cannot order add nothing.
pub fn bound_clamp(dbc: &mut Dbc, clamp: Clamp, max_hops: u32) -> Gate {
    if let Err(refusal) = CoincidentKeys::check(clamp.target, clamp.operand) {
        return refusal.into();
    }
    match clamp.outer {
        Extremum::Max => {
            // `B ≤ X`  ⟺  `bound − operand ≤ operand_offset − bound_offset`.
            let Some(gap) = clamp.operand_offset.checked_sub(clamp.bound_offset) else {
                return Gate::OffsetOverflow;
            };
            if query_diff(dbc, clamp.bound, clamp.operand, max_hops) > gap {
                return Gate::PremiseUnproven;
            }
            tighten(
                dbc,
                DiffKey::new(clamp.target, clamp.operand),
                clamp.operand_offset,
            );
        }
        Extremum::Min => {
            // `X ≤ B`  ⟺  `operand − bound ≤ bound_offset − operand_offset`.
            let (Some(gap), Some(floor)) = (
                clamp.bound_offset.checked_sub(clamp.operand_offset),
                clamp.operand_offset.checked_neg(),
            ) else {
                return Gate::OffsetOverflow;
            };
            if query_diff(dbc, clamp.operand, clamp.bound, max_hops) > gap {
                return Gate::PremiseUnproven;
            }
            tighten(dbc, DiffKey::new(clamp.operand, clamp.target), floor);
        }
    }
    Gate::Applied
}

/// The edges a capacity grow `cap' = cap · k` (`k ≥ 2`) proves, read from the
/// **pre-grow** state: every `t ≤ cap` among `keys` becomes `t < cap'`, since
/// `cap ≥ 1` gives `cap' ≥ cap + 1`. A key in `excluded` moves with the capacity
/// and keeps nothing. `None` when the state does not prove `cap ≥ 1`.
///
/// Read-only: the caller re-asserts the edges after the node's kills, which
/// would otherwise drop them.
#[must_use]
pub fn grown_edges(
    dbc: &Dbc,
    cap: u32,
    excluded: &[u32],
    keys: &[u32],
    max_hops: u32,
) -> Option<Vec<(DiffKey, MaxBound)>> {
    if !proves_at_least(dbc, cap, 1, max_hops) {
        return None;
    }
    let edges = keys
        .iter()
        .copied()
        .filter(|&t| t != cap && !excluded.contains(&t))
        .filter(|&t| query_diff(dbc, t, cap, max_hops) <= 0)
        .map(|t| (DiffKey::new(t, cap), MaxBound { limit: -1 }))
        .collect();
    Some(edges)
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOPS: u32 = 8;
    const SLOT: u32 = 1;
    const MASK: u32 = 2;
    const BASE: u32 = 3;
    const TARGET: u32 = 4;
    const OTHER: u32 = 5;
    const OFFSET: i128 = 3;

    fn edge(dbc: &mut Dbc, hi: u32, lo: u32, c: i128) {
        tighten(dbc, DiffKey::new(hi, lo), c);
    }

    fn at_least_zero(dbc: &mut Dbc, key: u32) {
        edge(dbc, SENTINEL_KEY, key, 0);
    }

    #[test]
    fn test_bound_mask_bounds_the_slot_once_the_mask_is_nonnegative() {
        let mut d = Dbc::new();
        at_least_zero(&mut d, MASK);
        assert_eq!(bound_mask(&mut d, SLOT, MASK, HOPS), Gate::Applied);
        assert!(query_diff(&d, SLOT, MASK, HOPS) <= 0);
        assert!(query_diff(&d, SENTINEL_KEY, SLOT, HOPS) <= 0);
    }

    #[test]
    fn test_bound_mask_refuses_an_unbounded_mask_and_changes_nothing() {
        let mut d = Dbc::new();
        let before = d.clone();
        assert_eq!(bound_mask(&mut d, SLOT, MASK, HOPS), Gate::PremiseUnproven);
        assert_eq!(d, before);
    }

    #[test]
    fn test_bound_quotient_needs_a_nonnegative_dividend() {
        let mut d = Dbc::new();
        // `base ≥ −OFFSET`, so `base + OFFSET ≥ 0`.
        edge(&mut d, SENTINEL_KEY, BASE, OFFSET);
        assert_eq!(
            bound_quotient(&mut d, TARGET, BASE, OFFSET, HOPS),
            Gate::Applied
        );
        assert!(query_diff(&d, TARGET, BASE, HOPS) <= OFFSET);

        let mut unproven = Dbc::new();
        assert_eq!(
            bound_quotient(&mut unproven, TARGET, BASE, OFFSET, HOPS),
            Gate::PremiseUnproven
        );
        assert_eq!(
            bound_quotient(&mut unproven, TARGET, BASE, i128::MIN, HOPS),
            Gate::OffsetOverflow
        );
    }

    #[test]
    fn test_floor_extremum_needs_both_arms() {
        let mut d = Dbc::new();
        at_least_zero(&mut d, SLOT);
        let before = d.clone();
        assert_eq!(
            floor_extremum(&mut d, TARGET, SLOT, MASK, HOPS),
            Gate::PremiseUnproven
        );
        assert_eq!(d, before);
        at_least_zero(&mut d, MASK);
        assert_eq!(
            floor_extremum(&mut d, TARGET, SLOT, MASK, HOPS),
            Gate::Applied
        );
        assert!(query_diff(&d, SENTINEL_KEY, TARGET, HOPS) <= 0);
    }

    #[test]
    fn test_bound_clamp_orders_its_bounds_before_concluding() {
        let clamp = Clamp {
            target: TARGET,
            operand: SLOT,
            operand_offset: 0,
            bound: MASK,
            bound_offset: 0,
            outer: Extremum::Max,
        };
        let mut unordered = Dbc::new();
        assert_eq!(
            bound_clamp(&mut unordered, clamp, HOPS),
            Gate::PremiseUnproven
        );

        let mut ordered = Dbc::new();
        // `B ≤ X`.
        edge(&mut ordered, MASK, SLOT, 0);
        assert_eq!(bound_clamp(&mut ordered, clamp, HOPS), Gate::Applied);
        assert!(query_diff(&ordered, TARGET, SLOT, HOPS) <= 0);

        let floor_side = Clamp {
            outer: Extremum::Min,
            ..clamp
        };
        let mut ordered_min = Dbc::new();
        // `X ≤ B`.
        edge(&mut ordered_min, SLOT, MASK, 0);
        assert_eq!(
            bound_clamp(&mut ordered_min, floor_side, HOPS),
            Gate::Applied
        );
        assert!(query_diff(&ordered_min, SLOT, TARGET, HOPS) <= 0);

        let overflowing = Clamp {
            operand_offset: i128::MIN,
            bound_offset: 1,
            ..clamp
        };
        assert_eq!(
            bound_clamp(&mut Dbc::new(), overflowing, HOPS),
            Gate::OffsetOverflow
        );
    }

    #[test]
    fn test_gates_refuse_a_result_stored_over_its_operand_and_change_nothing() {
        // Reddens without the refusal: `i = (i - 3) / 2` plants `i − i ≤ −3`, a
        // negative self-edge that makes the store contradictory.
        let mut d = Dbc::new();
        edge(&mut d, SENTINEL_KEY, BASE, 10);
        edge(&mut d, SENTINEL_KEY, MASK, 0);
        let before = d.clone();
        assert_eq!(
            bound_quotient(&mut d, BASE, BASE, -OFFSET, HOPS),
            Gate::TargetIsOperand
        );
        assert_eq!(bound_mask(&mut d, MASK, MASK, HOPS), Gate::TargetIsOperand);
        let clamp = Clamp {
            target: BASE,
            operand: BASE,
            operand_offset: -OFFSET,
            bound: MASK,
            bound_offset: 0,
            outer: Extremum::Max,
        };
        assert_eq!(bound_clamp(&mut d, clamp, HOPS), Gate::TargetIsOperand);
        let min_clamp = Clamp {
            outer: Extremum::Min,
            operand_offset: OFFSET,
            ..clamp
        };
        assert_eq!(bound_clamp(&mut d, min_clamp, HOPS), Gate::TargetIsOperand);
        assert_eq!(d, before);
    }

    #[test]
    fn test_grown_edges_turn_a_bound_below_capacity_strict() {
        const CAP: u32 = 6;
        let mut d = Dbc::new();
        edge(&mut d, SENTINEL_KEY, CAP, -1);
        edge(&mut d, SLOT, CAP, 0);
        edge(&mut d, OTHER, CAP, 0);
        let keys = [SLOT, OTHER, CAP, MASK];
        let edges = grown_edges(&d, CAP, &[OTHER], &keys, HOPS).expect("cap >= 1 is proven");
        assert_eq!(
            edges,
            vec![(DiffKey::new(SLOT, CAP), MaxBound { limit: -1 })]
        );
    }

    #[test]
    fn test_grown_edges_refuse_a_capacity_not_proven_positive() {
        const CAP: u32 = 6;
        let mut d = Dbc::new();
        edge(&mut d, SLOT, CAP, 0);
        assert!(grown_edges(&d, CAP, &[], &[SLOT], HOPS).is_none());
    }
}
