//! The publishing spelling of the grow: the replacement is bound to a temp, the
//! old buffer is released, and the place is re-pointed afterwards.
//!
//! The place still names the old buffer until the store, so the proof is
//! positional rather than name-based: the copy, the release and the store are
//! adjacent, and everything between the allocation and the copy is inert.
//!
//! Entry: a block. Exit: the plan for the publishing store that anchors the
//! grow, or the furthest premise any store reached.

use axle_hir_core::ids::LocalId;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

use crate::hir_passes::idioms::realloc_idiom::miss::Miss;
use crate::hir_passes::idioms::realloc_idiom::places::{
    copy_between, expr_mentions_place, lvalue_key, mentions_place, place_key, PlaceKey,
};
use crate::hir_passes::idioms::realloc_idiom::recognise::{
    allocation_binding, guard_can_move, reallocatable, Plan,
};

/// `let new = malloc(n); copy new ← place; drop place; place = new`, or the
/// same with the old buffer released after the store, from a snapshot:
/// `…; copy new ← place; let old = place; place = new; drop old`.
///
/// No call can run while the place is stale, and no path can leave the block
/// before the store republishes it.
pub(super) fn find_published_temp(block: &HirBlock) -> Result<Plan, Miss> {
    let mut furthest = Miss::NoRecognisedGrowShape;
    for store in 0..block.stmts.len() {
        match published_at(block, store) {
            Ok(plan) => return Ok(plan),
            Err(miss) => furthest = furthest.max(miss),
        }
    }
    Err(furthest)
}

/// The plan whose publishing store is `block.stmts[store]`, or the premise it
/// lacks.
fn published_at(block: &HirBlock, store: usize) -> Result<Plan, Miss> {
    let stmts = &block.stmts;
    let (old, new) = publication(&stmts[store]).ok_or(Miss::NoRecognisedGrowShape)?;
    // A place re-pointed to the buffer it already holds is not two buffers.
    if old == PlaceKey::of_local(new) {
        return Err(Miss::NoRecognisedGrowShape);
    }
    let release = match released_before(stmts, store, old) {
        Some(release) => release,
        None => released_after(block, store, old)?,
    };
    let copy = release.copy;
    let prefix = copy_between(&stmts[copy], &PlaceKey::of_local(new), &old)
        .ok_or(Miss::CopyNotALeadingPrefix)?;
    if !prefix.starts_at_slot_zero(&stmts[..copy]) {
        return Err(Miss::CopyCounterNotProvenZero);
    }
    let alloc = allocation_before(stmts, copy, new, old)?;
    if !guard_can_move(&prefix, &stmts[alloc + 1..copy]) {
        return Err(Miss::CheckedCountMovesBeforeTheAllocation);
    }
    Ok(Plan {
        old_expr: release.old_expr,
        alloc,
        copy,
        free: release.free,
        snapshot: release.snapshot,
        preserved: prefix.count,
        copy_bounds: prefix.bounds,
    })
}

/// Where a publishing store's old buffer is released, and the expression that
/// names that buffer at the allocation.
struct Release {
    /// Index of the copy, the last statement before the release sequence.
    copy: usize,
    /// Index of the `free_array`.
    free: usize,
    /// Index of the snapshot `let`, when the release follows the store.
    snapshot: Option<usize>,
    /// The old buffer as the allocation reads it: the place itself, since the
    /// place is not re-pointed until the store.
    old_expr: HirExpr,
}

/// `copy; drop place; place = new` — the release spliced before the store,
/// addressed at the place.
fn released_before(stmts: &[HirStmt], store: usize, old: PlaceKey) -> Option<Release> {
    let free = store.checked_sub(1)?;
    if place_key(stmts[free].kind.freed_array_block()?)? != old {
        return None;
    }
    Some(Release {
        copy: free.checked_sub(1)?,
        free,
        snapshot: None,
        old_expr: stmts[free].kind.freed_array_block()?.clone(),
    })
}

/// `copy; let snap = place; place = new; drop snap` — the release after the
/// store, from a snapshot of the place.
///
/// The snapshot names the old buffer and nothing else may read it: once the
/// free is gone it holds the pointer `realloc` may have moved. Its own
/// initialiser is the place, which at the allocation still reads the old
/// buffer, so that is what the stamp names.
fn released_after(block: &HirBlock, store: usize, old: PlaceKey) -> Result<Release, Miss> {
    let stmts = &block.stmts;
    let free = store + 1;
    let snapshot = store.checked_sub(1).ok_or(Miss::NoRecognisedGrowShape)?;
    let released = stmts.get(free).ok_or(Miss::NoRecognisedGrowShape)?;
    let snap = released
        .kind
        .freed_array_block()
        .and_then(HirExpr::reads_local)
        .ok_or(Miss::NoRecognisedGrowShape)?;
    let HirStmtKind::VariableDecl(decl) = &stmts[snapshot].kind else {
        return Err(Miss::NoRecognisedGrowShape);
    };
    let init = decl.init.as_ref().ok_or(Miss::NoRecognisedGrowShape)?;
    if decl.local != snap || place_key(init) != Some(old) {
        return Err(Miss::NoRecognisedGrowShape);
    }
    let snap_place = PlaceKey::of_local(snap);
    let read_elsewhere = stmts
        .iter()
        .enumerate()
        .filter(|&(i, _)| i != snapshot && i != free)
        .any(|(_, st)| mentions_place(st, snap_place))
        || block
            .result
            .as_deref()
            .is_some_and(|tail| expr_mentions_place(tail, snap_place));
    if read_elsewhere {
        return Err(Miss::OldBufferStillNamed);
    }
    Ok(Release {
        copy: snapshot.checked_sub(1).ok_or(Miss::NoRecognisedGrowShape)?,
        free,
        snapshot: Some(snapshot),
        old_expr: init.clone(),
    })
}

/// The index of the allocation binding `new`, searching back from the copy
/// through statements that cannot observe the buffer at `old`.
///
/// An allocation `realloc` cannot take over ends the search: it is the binding
/// of `new`, and the statements before it cannot make it one.
fn allocation_before(
    stmts: &[HirStmt],
    copy: usize,
    new: LocalId,
    old: PlaceKey,
) -> Result<usize, Miss> {
    let mut i = copy;
    loop {
        i = i
            .checked_sub(1)
            .ok_or(Miss::ReplacementAllocationNotAdjacent)?;
        if let Some(alloc) = allocation_binding(&stmts[i], new) {
            return match reallocatable(alloc) {
                true => Ok(i),
                false => Err(Miss::AllocationTierCannotRealloc),
            };
        }
        if !inert_between(&stmts[i], old) {
            return Err(Miss::ReplacementAllocationNotAdjacent);
        }
    }
}

/// A statement that can neither observe the buffer at `place`, reach it through
/// a callee, nor leave the block — the only thing tolerated between the
/// allocation and the copy that carries the buffer across.
///
/// A binding is the only statement kind that cannot transfer control, and a
/// pure arithmetic leaf is the only initialiser that can neither call nor read
/// through a receiver; the mention test then rules out the one remaining case,
/// a leaf that is itself a read of the place.
fn inert_between(st: &HirStmt, place: PlaceKey) -> bool {
    let HirStmtKind::VariableDecl(d) = &st.kind else {
        return false;
    };
    match d.init.as_ref() {
        None => true,
        Some(init) => init.is_pure_arith_leaf() && !expr_mentions_place(init, place),
    }
}

/// `place = local` — the store that republishes the place with the new buffer.
fn publication(st: &HirStmt) -> Option<(PlaceKey, LocalId)> {
    let HirStmtKind::Expression(e) = &st.kind else {
        return None;
    };
    let HirExprKind::Assign(a) = &e.kind else {
        return None;
    };
    let HirExprKind::Local(new) = &a.value.kind else {
        return None;
    };
    Some((lvalue_key(&a.target)?, *new))
}
