//! The element interval of a table whose stores read the table itself.
//!
//! `ways[a] = (ways[a] + ways[a - c]) % M` has no first-pass answer: the stored
//! value depends on cells, and a cell read before the table is understood is the
//! whole window. What bounds it is an induction on the cells — if every cell is in
//! `C` now, the value the store computes is in `C` again, and the cells start in
//! `C` — and the interval `C` has to be proposed, not derived.
//!
//! The proposals are the moduli and masks of the body: the widening ladder the
//! range interpretation already carries ([`RangeCtx::widen_thresholds`]) is the
//! list of the magnitudes the body itself pins a value to. Each proposal is
//! *checked*, never trusted: the stores are re-evaluated with every cell of the
//! table read as the proposal, and it stands only when the initial contents and
//! every stored value (confined to the cell width, as in the first pass) are
//! inside it. A proposal that stands holds for every cell at every moment, because
//! each cell holds the initial contents or a stored value and a stored value is
//! computed from cells that held a value of `C` — the argument does not depend on
//! the order, count or reachability of the stores.
//!
//! Which way conservative runs: a proposal the check refuses costs the table its
//! interval, and a body with no modulus proposes nothing, so the answer is the
//! window the first pass already gave.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::LocalId;
use axle_interval::Interval;

use axle_hir::stmt::HirBlock;

use super::declared::Declaration;
use super::uses::TableUses;
use crate::hir_analyses::range::RangeCtx;

/// The most magnitudes proposed for one table, smallest first: each costs a scan
/// of the whole body, and a body pinning values by more moduli than this is
/// pinning them by something other than the table's own recurrence.
const PROPOSAL_LIMIT: usize = 8;

/// The tightest proposal for the cells of `table` that survives its own stores,
/// or `None` when no proposal does.
pub(super) fn inductive_contents(
    ctx: &RangeCtx,
    body: &HirBlock,
    candidates: &HashSet<LocalId>,
    table: LocalId,
    declaration: &Declaration,
) -> Option<Interval> {
    let hypotheses = proposals(ctx.widen_thresholds(), declaration.window);
    hypotheses.into_iter().find(|hypothesis| {
        ctx.with_element_ranges(HashMap::from([(table, *hypothesis)]), |assuming| {
            let uses = TableUses::scan(assuming, body, candidates);
            let contents = declaration.contents(uses.stored_intervals(table).iter().copied());
            !contents.is_empty() && contents.le(*hypothesis)
        })
    })
}

/// The intervals worth testing for a cell of element window `window`, tightest
/// magnitude first and the non-negative form before the symmetric one.
fn proposals(thresholds: &[i128], window: Interval) -> Vec<Interval> {
    let mut magnitudes: Vec<i128> = thresholds.iter().copied().filter(|m| *m > 0).collect();
    magnitudes.sort_unstable();
    magnitudes.dedup();
    magnitudes
        .into_iter()
        .take(PROPOSAL_LIMIT)
        .flat_map(|m| [Interval::range(0, m), Interval::range(-m, m)])
        .filter(|candidate| candidate.le(window))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_proposals_orders_the_tightest_magnitude_first_and_the_nonnegative_form_first() {
        let window = Interval::range(-128, 127);
        assert_eq!(
            proposals(&[9, -9, 3, -3], window),
            vec![
                Interval::range(0, 3),
                Interval::range(-3, 3),
                Interval::range(0, 9),
                Interval::range(-9, 9),
            ]
        );
    }

    #[test]
    fn test_proposals_drops_a_proposal_the_element_type_cannot_hold() {
        let window = Interval::range(0, 255);
        assert_eq!(
            proposals(&[200, 300], window),
            vec![Interval::range(0, 200)]
        );
    }

    #[test]
    fn test_proposals_of_a_body_with_no_modulus_is_empty() {
        assert!(proposals(&[], Interval::range(0, 255)).is_empty());
    }

    #[test]
    fn test_proposals_caps_the_number_of_magnitudes() {
        let thresholds: Vec<i128> = (1..=100).collect();
        let all = proposals(&thresholds, Interval::range(-1000, 1000));
        assert_eq!(all.len(), PROPOSAL_LIMIT * 2);
        assert_eq!(all[0], Interval::range(0, 1));
    }
}
