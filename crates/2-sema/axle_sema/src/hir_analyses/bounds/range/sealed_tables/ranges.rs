//! The join itself: sealed tables in, element intervals out.
//!
//! Every stored value and every initializer is evaluated with every local
//! unknown ([`super::unbound`]). A store that reads a table (`t[i] = t[j] + 1`)
//! reads it as ⊤ for the same reason, which widens that table to its window: one
//! pass is enough because no table's interval feeds another's.
//!
//! Entry: a context that carries no element ranges yet. Exit: an entry only for
//! a sealed table, and only when it is strictly narrower than the element type.

use std::collections::HashMap;

use axle_hir::{HirBlock, LocalId};

use axle_sema_kernel::interval::Interval;

use super::declared::Declarations;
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
        .filter(|id| uses.sealed(*id))
        .filter_map(|id| {
            let declaration = declarations.get(id)?;
            let stored = uses.stored_intervals(id).iter().copied();
            let contents = Interval::cell_contents(declaration.initial, stored, declaration.window);
            informative(contents, declaration.window).then_some((id, contents))
        })
        .collect()
}

/// Whether `contents` says more than the element type already does.
fn informative(contents: Interval, window: Interval) -> bool {
    !contents.is_empty() && contents != window
}
