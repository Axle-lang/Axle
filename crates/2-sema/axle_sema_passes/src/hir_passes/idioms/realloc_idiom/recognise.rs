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
//! merely unmentioned.

use axle_common::{DataInit, IntKind};
use axle_hir_core::ids::LocalId;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{CopyBounds, HirAllocStrategy};

use axle_hir::expr::{HirExpr, HirExprKind, HirNewArray};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

use crate::hir_passes::idioms::realloc_idiom::places::{
    copy_between, expr_mentions_place, freed_local, freed_place, freed_ptr, lvalue_key,
    mentions_place, place_key, CopiedPrefix, PlaceKey,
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

/// The plan for `block`, if its statement list holds one recognisable idiom.
///
/// The two shapes are mutually exclusive on their evidence — one keys on a
/// binding of the *old* buffer, the other on a store publishing the *new* one —
/// so the order they are tried in decides nothing.
pub(crate) fn find(block: &HirBlock) -> Option<Plan> {
    find_overwritten_place(block).or_else(|| find_published_temp(block))
}

/// `let old = place; place = malloc(n); copy place ← old; drop old`.
///
/// The place is re-pointed by the allocation itself, so the old buffer survives
/// only in `old`. Scanning the block for every other mention of that local is
/// then a complete proof that nothing reads it after the rewrite: a local is
/// not reachable from a callee, so a statement that does not name it cannot
/// observe it.
fn find_overwritten_place(block: &HirBlock) -> Option<Plan> {
    let stmts = &block.stmts;
    let free = stmts.iter().position(|s| freed_local(s).is_some())?;
    let old = freed_local(&stmts[free])?;
    let decl = stmts[..free]
        .iter()
        .position(|s| matches!(&s.kind, HirStmtKind::VariableDecl(d) if d.local == old))?;
    let init = match &stmts[decl].kind {
        HirStmtKind::VariableDecl(d) => d.init.as_ref()?,
        _ => return None,
    };
    if !matches!(init.ty, HirType::Array { .. }) {
        return None;
    }
    let place = place_key(init)?;
    let alloc = (decl + 1..free).find(|&i| allocates_into(&stmts[i], &place))?;
    let bound = PlaceKey::of_local(old);
    let copy = (alloc + 1..free).find(|&i| copy_between(&stmts[i], &place, &bound).is_some())?;
    let prefix = copy_between(&stmts[copy], &place, &bound)?;
    if !prefix.starts_at_slot_zero(&stmts[..copy]) {
        return None;
    }
    if !guard_can_move(&prefix, &stmts[alloc + 1..copy]) {
        return None;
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
    if block
        .result
        .as_deref()
        .is_some_and(|tail| expr_mentions_place(tail, bound))
    {
        return None;
    }
    let old_expr = freed_ptr(&stmts[free])?.clone();
    (elsewhere == 0).then_some(Plan {
        old_expr,
        alloc,
        copy,
        free,
        snapshot: None,
        preserved: prefix.count,
        copy_bounds: prefix.bounds,
    })
}

/// `let new = malloc(n); copy new ← place; drop place; place = new`, or the
/// same with the old buffer released after the store, from a snapshot:
/// `…; copy new ← place; let old = place; place = new; drop old`.
///
/// The place still names the old buffer until the store, so the proof is
/// positional rather than name-based: the copy, the release and the store are
/// adjacent, and everything between the allocation and the copy is inert. No
/// call can run while the place is stale, and no path can leave the block
/// before the store republishes it.
fn find_published_temp(block: &HirBlock) -> Option<Plan> {
    (0..block.stmts.len()).find_map(|store| published_at(block, store))
}

/// The plan whose publishing store is `block.stmts[store]`, if there is one.
fn published_at(block: &HirBlock, store: usize) -> Option<Plan> {
    let stmts = &block.stmts;
    let (old, new) = publication(&stmts[store])?;
    // A place re-pointed to the buffer it already holds is not two buffers.
    if old == PlaceKey::of_local(new) {
        return None;
    }
    let release =
        released_before(stmts, store, old).or_else(|| released_after(block, store, old))?;
    let copy = release.copy;
    let prefix = copy_between(&stmts[copy], &PlaceKey::of_local(new), &old)?;
    if !prefix.starts_at_slot_zero(&stmts[..copy]) {
        return None;
    }
    let alloc = allocation_before(stmts, copy, new, old)?;
    if !guard_can_move(&prefix, &stmts[alloc + 1..copy]) {
        return None;
    }
    Some(Plan {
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
    if freed_place(&stmts[free])? != old {
        return None;
    }
    Some(Release {
        copy: free.checked_sub(1)?,
        free,
        snapshot: None,
        old_expr: freed_ptr(&stmts[free])?.clone(),
    })
}

/// `copy; let snap = place; place = new; drop snap` — the release after the
/// store, from a snapshot of the place.
///
/// The snapshot names the old buffer and nothing else may read it: once the
/// free is gone it holds the pointer `realloc` may have moved. Its own
/// initialiser is the place, which at the allocation still reads the old
/// buffer, so that is what the stamp names.
fn released_after(block: &HirBlock, store: usize, old: PlaceKey) -> Option<Release> {
    let stmts = &block.stmts;
    let free = store + 1;
    let snapshot = store.checked_sub(1)?;
    let snap = freed_local(stmts.get(free)?)?;
    let HirStmtKind::VariableDecl(decl) = &stmts[snapshot].kind else {
        return None;
    };
    let init = decl.init.as_ref()?;
    if decl.local != snap || place_key(init)? != old {
        return None;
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
        return None;
    }
    Some(Release {
        copy: snapshot.checked_sub(1)?,
        free,
        snapshot: Some(snapshot),
        old_expr: init.clone(),
    })
}

/// The index of the allocation binding `new`, searching back from the copy
/// through statements that cannot observe the buffer at `old`.
fn allocation_before(stmts: &[HirStmt], copy: usize, new: LocalId, old: PlaceKey) -> Option<usize> {
    let mut i = copy;
    loop {
        i = i.checked_sub(1)?;
        if binds_allocation(&stmts[i], new) {
            return Some(i);
        }
        if !inert_between(&stmts[i], old) {
            return None;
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
fn guard_can_move(prefix: &CopiedPrefix, window: &[HirStmt]) -> bool {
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
/// statement
/// is refused — control flow may call, and a release runs a destructor — which
/// leaves the loop in place rather than read a count that moved.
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

/// `place = new T[count]` in the one tier `realloc` can take over.
fn allocates_into(st: &HirStmt, place: &PlaceKey) -> bool {
    let HirStmtKind::Expression(e) = &st.kind else {
        return false;
    };
    let HirExprKind::Assign(a) = &e.kind else {
        return false;
    };
    if lvalue_key(&a.target) != Some(*place) {
        return false;
    }
    let HirExprKind::NewArray(m) = &a.value.kind else {
        return false;
    };
    reallocatable(m)
}

/// `let new = new T[count]` in that same tier.
fn binds_allocation(st: &HirStmt, new: LocalId) -> bool {
    let HirStmtKind::VariableDecl(d) = &st.kind else {
        return false;
    };
    if d.local != new {
        return false;
    }
    let Some(init) = d.init.as_ref() else {
        return false;
    };
    let HirExprKind::NewArray(m) = &init.kind else {
        return false;
    };
    reallocatable(m)
}

/// The tier and fill contract `realloc` can honour, and an allocation not
/// already stamped — re-stamping one would name a buffer a previous rewrite
/// already consumed.
///
/// A zeroed buffer of plain scalars qualifies: its slots past the preserved copy
/// owe a clear, which the grown allocation performs itself. A buffer zeroed
/// because its elements own something does not, since the old block's per-element
/// teardown is not the grown block's.
fn reallocatable(m: &HirNewArray) -> bool {
    let zeroed = m.data_init == DataInit::Zeroed;
    matches!(
        m.strategy,
        HirAllocStrategy::LibcMalloc | HirAllocStrategy::LibcCalloc
    ) && (!zeroed || m.elem.is_value_primitive())
        && m.supersedes.is_none()
}
