//! The two recognisers — one per direction the place can be re-pointed — and
//! the obligations each one discharges before a [`Plan`] is returned.
//!
//! Both answer the same question: *is one buffer copied into another and then
//! released, on this straight line of statements?* They differ only in what the
//! evidence has to be, because what can observe the old buffer differs.
//!
//! When the allocation writes the place, the old buffer survives only in a
//! local the block can be scanned for. When the allocation is bound to a temp
//! and the place is published afterwards, the old buffer lives in the place
//! itself, which any callee reaching the receiver can read — so the span
//! between the allocation and the store is required to be inert instead of
//! merely unmentioned. That second spelling lives in `published`.
//!
//! Each recogniser answers with a [`Plan`] or the [`Miss`] it stopped at, so the
//! journal's refusal and the rewrite's refusal are one derivation.

use axle_common::{DataInit, IntKind};
use axle_hir_core::ids::{HirNodeId, LocalId};
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{CopyBounds, HirAllocStrategy};

use axle_hir::expr::{HirExpr, HirExprKind, HirNewArray};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

use crate::hir_passes::idioms::realloc_idiom::miss::Miss;
use crate::hir_passes::idioms::realloc_idiom::places::{
    copy_between, expr_mentions_place, lvalue_key, mentions_place, place_key, CopiedPrefix,
    PlaceKey,
};
use crate::hir_passes::idioms::realloc_idiom::published::find_published_temp;
use crate::hir_passes::idioms::realloc_idiom::site::{
    candidate_allocation, releases_with_element_cleanup,
};

/// A recognised rewrite: which statements to delete, and what to stamp.
pub(crate) struct Plan {
    /// The expression naming the superseded buffer — the freed pointer itself,
    /// reused rather than synthesised, so it keeps the node id and type the
    /// front-end gave it.
    pub(crate) old_expr: HirExpr,
    /// Index of the statement whose allocation is stamped.
    pub(crate) alloc: usize,
    /// Index of the copy, deleted.
    pub(crate) copy: usize,
    /// Index of the `free_array(old)`, deleted.
    pub(crate) free: usize,
    /// Index of the snapshot `let` a release after the store reads the old
    /// buffer from. The stamp takes over its initialiser, so the `let` goes with
    /// the free: left in place it would share a node id with the stamp.
    pub(crate) snapshot: Option<usize>,
    /// The copy's element count — the witness kept on the stamp.
    pub(crate) preserved: HirExpr,
    /// Whether the copy's accesses were proven, or keep their guard.
    pub(crate) copy_bounds: CopyBounds,
}

/// What the recognisers conclude about one block.
pub(crate) enum Finding {
    /// The block does not both allocate an array and release one.
    NotASite,
    /// The block is a candidate and lacks a premise; `anchor` is the node of
    /// the allocation the verdict is filed under.
    Refused { miss: Miss, anchor: HirNodeId },
    /// The block holds one recognisable idiom.
    Plan(Box<Plan>),
}

/// The finding for `block`: the plan, if its statement list holds one
/// recognisable idiom, or the furthest premise the two shapes reached.
///
/// The two shapes are mutually exclusive on their evidence — one keys on a
/// binding of the *old* buffer, the other on a store publishing the *new* one —
/// so the order they are tried in decides nothing.
pub(crate) fn find(block: &HirBlock) -> Finding {
    let Some(anchor) = candidate_allocation(block) else {
        return Finding::NotASite;
    };
    let overwritten = match find_overwritten_place(block) {
        Ok(plan) => return Finding::Plan(Box::new(plan)),
        Err(miss) => miss,
    };
    let published = match find_published_temp(block) {
        Ok(plan) => return Finding::Plan(Box::new(plan)),
        Err(miss) => miss,
    };
    let furthest = overwritten.max(published);
    let miss = match (furthest, releases_with_element_cleanup(block)) {
        (Miss::NoRecognisedGrowShape, true) => Miss::ReleaseCarriesElementCleanup,
        (furthest, _) => furthest,
    };
    Finding::Refused { miss, anchor }
}

/// `let old = place; place = malloc(n); copy place ← old; drop old`.
///
/// The place is re-pointed by the allocation itself, so the old buffer survives
/// only in `old`. Scanning the block for every other mention of that local is
/// then a complete proof that nothing reads it after the rewrite: a local is
/// not reachable from a callee, so a statement that does not name it cannot
/// observe it.
fn find_overwritten_place(block: &HirBlock) -> Result<Plan, Miss> {
    let stmts = &block.stmts;
    let freed_local = |stmt: &HirStmt| stmt.kind.freed_array_block()?.reads_local();
    let (free, old) = stmts
        .iter()
        .enumerate()
        .find_map(|(at, stmt)| Some((at, freed_local(stmt)?)))
        .ok_or(Miss::NoRecognisedGrowShape)?;
    let decl = stmts[..free]
        .iter()
        .position(|s| matches!(&s.kind, HirStmtKind::VariableDecl(d) if d.local == old))
        .ok_or(Miss::NoRecognisedGrowShape)?;
    let HirStmtKind::VariableDecl(declaration) = &stmts[decl].kind else {
        return Err(Miss::NoRecognisedGrowShape);
    };
    let init = declaration
        .init
        .as_ref()
        .ok_or(Miss::NoRecognisedGrowShape)?;
    if !matches!(init.ty, HirType::Array { .. }) {
        return Err(Miss::NoRecognisedGrowShape);
    }
    let place = place_key(init).ok_or(Miss::NoRecognisedGrowShape)?;
    let Some(alloc) = (decl + 1..free).find(|&i| allocates_into(&stmts[i], &place)) else {
        let shaped = (decl + 1..free).any(|i| allocation_into(&stmts[i], &place).is_some());
        return Err(match shaped {
            true => Miss::AllocationTierCannotRealloc,
            false => Miss::NoRecognisedGrowShape,
        });
    };
    let bound = PlaceKey::of_local(old);
    let (copy, prefix) = (alloc + 1..free)
        .find_map(|i| copy_between(&stmts[i], &place, &bound).map(|prefix| (i, prefix)))
        .ok_or(Miss::CopyNotALeadingPrefix)?;
    if !prefix.starts_at_slot_zero(&stmts[..copy]) {
        return Err(Miss::CopyCounterNotProvenZero);
    }
    if !guard_can_move(&prefix, &stmts[alloc + 1..copy]) {
        return Err(Miss::CheckedCountMovesBeforeTheAllocation);
    }
    // Nowhere else may name the old buffer: after the rewrite it is memory the
    // allocator may have moved, and the free that bounded its life is gone. The
    // block's tail counts — scanning only `stmts` would let
    // `{ …; drop old; old[0] }` fold into a read of a moved buffer.
    let elsewhere = stmts
        .iter()
        .enumerate()
        .filter(|&(i, _)| i != decl && i != copy && i != free)
        .filter(|(_, s)| mentions_place(s, bound))
        .count();
    let tail_names_old = block
        .result
        .as_deref()
        .is_some_and(|tail| expr_mentions_place(tail, bound));
    if tail_names_old || elsewhere != 0 {
        return Err(Miss::OldBufferStillNamed);
    }
    let old_expr = stmts[free]
        .kind
        .freed_array_block()
        .ok_or(Miss::NoRecognisedGrowShape)?
        .clone();
    Ok(Plan {
        old_expr,
        alloc,
        copy,
        free,
        snapshot: None,
        preserved: prefix.count,
        copy_bounds: prefix.bounds,
    })
}

/// Whether a checked copy's guard can move from the copy to the allocation.
///
/// The guard compares the count to both lengths at the allocation, so the
/// count must read there what it reads at the copy: a literal, or a pure read
/// of a place no statement of `window` — the span between the two — can
/// write. A window statement qualifies when it is a binding, or a store into
/// another place, and computes nothing that could call: then no callee runs
/// in the window to reach the place either.
///
/// The count is signed, as the loop's `i < n` compared it. A proven copy has no
/// guard to move.
pub(super) fn guard_can_move(prefix: &CopiedPrefix, window: &[HirStmt]) -> bool {
    match prefix.bounds {
        CopyBounds::Proven => true,
        CopyBounds::Checked => count_is_stable(&prefix.count, window),
    }
}

fn count_is_stable(count: &HirExpr, window: &[HirStmt]) -> bool {
    if !count.ty.int_kind().is_some_and(IntKind::is_signed) {
        return false;
    }
    if matches!(count.kind, HirExprKind::IntLiteral(_)) {
        return true;
    }
    let Some(place) = place_key(count) else {
        return false;
    };
    window.iter().all(|st| leaves_place(st, place))
}

/// A window statement that cannot change `place`: a binding of another local
/// with a call-free initialiser, or a call-free store into another place. The
/// count's own binding is refused with the rest — the guard reads the count at
/// the allocation, where a local declared later is not bound yet. Every other
/// statement is refused — control flow may call, and a release runs a
/// destructor — which leaves the loop in place rather than read a count that
/// moved.
fn leaves_place(st: &HirStmt, place: PlaceKey) -> bool {
    if let HirStmtKind::VariableDecl(d) = &st.kind {
        return PlaceKey::of_local(d.local) != place
            && d.init.as_ref().is_none_or(HirExpr::is_pure_arith_leaf);
    }
    let HirStmtKind::Expression(e) = &st.kind else {
        return false;
    };
    let HirExprKind::Assign(a) = &e.kind else {
        return false;
    };
    lvalue_key(&a.target).is_some_and(|written| written != place) && a.value.is_pure_arith_leaf()
}

/// `place = new T[count]`, in whatever tier.
fn allocation_into<'a>(st: &'a HirStmt, place: &PlaceKey) -> Option<&'a HirNewArray> {
    let HirStmtKind::Expression(e) = &st.kind else {
        return None;
    };
    let HirExprKind::Assign(a) = &e.kind else {
        return None;
    };
    if lvalue_key(&a.target) != Some(*place) {
        return None;
    }
    let HirExprKind::NewArray(allocation) = &a.value.kind else {
        return None;
    };
    Some(allocation)
}

/// `place = new T[count]` in the one tier `realloc` can take over.
fn allocates_into(st: &HirStmt, place: &PlaceKey) -> bool {
    allocation_into(st, place).is_some_and(reallocatable)
}

/// `let new = new T[count]`, in whatever tier.
pub(super) fn allocation_binding(st: &HirStmt, new: LocalId) -> Option<&HirNewArray> {
    let HirStmtKind::VariableDecl(d) = &st.kind else {
        return None;
    };
    if d.local != new {
        return None;
    }
    let HirExprKind::NewArray(allocation) = &d.init.as_ref()?.kind else {
        return None;
    };
    Some(allocation)
}

/// The tier and fill contract `realloc` can honour, and an allocation not
/// already stamped — re-stamping one would name a buffer a previous rewrite
/// already consumed.
///
/// A zeroed buffer of plain scalars qualifies: its slots past the preserved copy
/// owe a clear, which the grown allocation performs itself. A buffer zeroed
/// because its elements own something does not, since the old block's per-element
/// teardown is not the grown block's.
pub(super) fn reallocatable(m: &HirNewArray) -> bool {
    let zeroed = m.data_init == DataInit::Zeroed;
    matches!(
        m.strategy,
        HirAllocStrategy::LibcUnzeroed | HirAllocStrategy::LibcZeroed
    ) && (!zeroed || m.elem.is_value_primitive())
        && m.supersedes.is_none()
}
