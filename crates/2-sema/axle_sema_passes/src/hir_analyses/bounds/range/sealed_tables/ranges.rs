//! The join itself: sealed tables in, element intervals out.
//!
//! Every stored value and every initializer is evaluated with every local
//! unknown ([`super::unbound`]), except that a stored value sees the `for v of
//! lo..hi` counters its store sits inside, at their range. A store that reads a table (`t[i] = t[j] + 1`)
//! reads it as ⊤ for the same reason, which widens that table to its window: one
//! pass is enough because no table's interval feeds another's.
//!
//! The one exception is a table whose own stores read its own cells. Its first
//! pass gives an interval, and [`super::inductive`] then asks whether a tighter
//! one survives the stores.
//!
//! Entry: a context that carries no element ranges yet. Exit: an entry only for
//! a sealed table, and only when it is strictly narrower than the element type;
//! the context carries no element ranges still, the caller installs the result.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::LocalId;
use axle_interval::Interval;

use axle_hir::stmt::HirBlock;

use super::declared::{Declaration, Declarations};
use super::inductive::inductive_contents;
use super::uses::TableUses;
use crate::hir_analyses::range::RangeCtx;

/// The proven element interval of every sealed table declared in `body`.
pub(crate) fn element_ranges(ctx: &RangeCtx, body: &HirBlock) -> HashMap<LocalId, Interval> {
    let declarations = Declarations::scan(ctx, body);
    let candidates = declarations.candidates();
    if candidates.is_empty() {
        return HashMap::new();
    }
    let uses = TableUses::scan(ctx, body, &candidates);
    candidates
        .iter()
        .copied()
        .filter(|table| uses.sealed(*table))
        .filter_map(|table| {
            let declaration = declarations.get(table)?;
            let contents = contents(ctx, body, &candidates, &uses, table, declaration);
            declaration.narrows(contents).then_some((table, contents))
        })
        .collect()
}

/// What the stores of `table` join to, tightened by induction when they read
/// the table's own cells.
fn contents(
    ctx: &RangeCtx,
    body: &HirBlock,
    candidates: &HashSet<LocalId>,
    uses: &TableUses,
    table: LocalId,
    declaration: &Declaration,
) -> Interval {
    let joined = declaration.contents(uses.stored_intervals(table).iter().copied());
    if !uses.self_referential(table) {
        return joined;
    }
    inductive_contents(ctx, body, candidates, table, declaration)
        .map_or(joined, |proven| joined.meet(proven))
}
