//! The vocabulary the recogniser reasons in: *which buffer* a statement names,
//! and *whether* a subtree names it.
//!
//! A buffer is addressed here by the place that holds it — a `self` field or a
//! local — never by the expression spelling it, so the two directions of the
//! idiom (the old buffer bound to a temp, or the new one bound to a temp) are
//! the same question asked with the two places swapped.
//!
//! Every predicate is total and conservative: an expression this module cannot
//! reduce to a place answers `None`, and the caller refuses the rewrite.

use axle_hir_core::ids::LocalId;
use axle_hir_core::ops::{ArithOp, CmpOp};
use axle_hir_core::verdict::{ArrayElementCleanup, BoundsCheckPolicy, BulkBounds, CopyBounds};

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue, HirRangeBinary};
use axle_hir::stmt::{HirForOfStmt, HirForPattern, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, walk_hir_lvalue, walk_hir_stmt, HirVisit};

/// The prefix a copy carries across: how many elements, whether its accesses
/// were proven, and where its first index comes from.
#[derive(Debug)]
pub(crate) struct CopiedPrefix {
    pub(crate) count: HirExpr,
    pub(crate) bounds: CopyBounds,
    pub(crate) first_index: FirstIndex,
}

/// Where a copy's first index comes from.
///
/// `count` is a number of *leading* elements only when the copy starts at slot
/// zero: a copy from `lo` leaves `[0..lo)` as the allocator returned it, which
/// an in-place grow would fill with the old buffer's contents instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FirstIndex {
    /// The statement itself starts at the literal zero.
    Zero,
    /// A counter the loop reads and does not initialise: what it holds on
    /// entry is stated by the statements before the loop.
    Counter(LocalId),
}

impl CopiedPrefix {
    /// Whether the copy starts at slot zero, `before` being the statements of
    /// the block that precede it.
    ///
    /// A counter is proven by the last statement that names it: that one must
    /// set it to the literal zero. One declared outside the block, or read or
    /// rewritten in between, proves nothing and the copy is left a loop.
    pub(crate) fn starts_at_slot_zero(&self, before: &[HirStmt]) -> bool {
        let counter = match self.first_index {
            FirstIndex::Zero => return true,
            FirstIndex::Counter(counter) => counter,
        };
        let place = PlaceKey::of_local(counter);
        before
            .iter()
            .rev()
            .find(|st| declares(st, counter) || mentions_place(st, place))
            .is_some_and(|st| sets_to_zero(st, counter))
    }
}

/// Whether `st` is the declaration of `local`.
fn declares(st: &HirStmt, local: LocalId) -> bool {
    matches!(&st.kind, HirStmtKind::VariableDecl(decl) if decl.local == local)
}

/// `let counter = 0;` or `counter = 0;`, a cast of the literal included: it
/// changes the width the zero is held in, not the zero.
fn sets_to_zero(st: &HirStmt, counter: LocalId) -> bool {
    let value = match &st.kind {
        HirStmtKind::VariableDecl(decl) if decl.local == counter => decl.init.as_ref(),
        HirStmtKind::Expression(store) => match &store.kind {
            HirExprKind::Assign(assign)
                if lvalue_key(&assign.target) == Some(PlaceKey::of_local(counter)) =>
            {
                Some(assign.value.as_ref())
            }
            _ => None,
        },
        _ => None,
    };
    value.is_some_and(|value| matches!(value.peel_casts().kind, HirExprKind::IntLiteral(0)))
}

/// A place expressed as a comparable key — a self field or a local.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub(crate) enum PlaceKey {
    SelfField(u32),
    Local(u32),
}

impl PlaceKey {
    /// The place a local names, for a caller holding the id rather than the
    /// read expression.
    pub(crate) fn of_local(id: LocalId) -> Self {
        PlaceKey::Local(id.0)
    }
}

/// The place an expression *reads*, or `None` when it is not a plain read of
/// one — which is also the purity gate: a place key is re-read at the
/// allocation site instead of at the site it was written, so only a read with
/// no side effect and no intervening evaluation may be keyed.
pub(crate) fn place_key(e: &HirExpr) -> Option<PlaceKey> {
    match &e.kind {
        HirExprKind::Field(f) if is_self(&f.receiver) => Some(PlaceKey::SelfField(f.index)),
        HirExprKind::Local(id) => Some(PlaceKey::Local(id.0)),
        _ => None,
    }
}

/// The place an assignment *writes*, under the same restriction.
pub(crate) fn lvalue_key(lv: &HirLValue) -> Option<PlaceKey> {
    match lv {
        HirLValue::Field {
            receiver, index, ..
        } if is_self(receiver) => Some(PlaceKey::SelfField(*index)),
        HirLValue::Local(id) => Some(PlaceKey::Local(id.0)),
        HirLValue::Field { .. }
        | HirLValue::Param(_)
        | HirLValue::Index { .. }
        | HirLValue::Deref(_)
        | HirLValue::Error => None,
    }
}

fn is_self(e: &HirExpr) -> bool {
    matches!(&e.kind, HirExprKind::SelfExpr)
        || matches!(&e.kind, HirExprKind::Param(id) if id.0 == 0)
}

/// The prefix `dst[..n] = src[..n]` carried across, whichever way the front
/// end spells it — the count `n`.
///
/// Three spellings occur. A bulk [`HirStmtKind::ArrayCopy`] is what a
/// `memcpy`-shaped copy lowers to. A container's own grow helper keeps an
/// explicit loop instead, because the bulk-copy recogniser does not claim a
/// field-to-local copy: either `while (i < n) { dst[i] = src[i]; i = i + 1 }` or
/// `for (i of 0..n) { dst[i] = src[i]; }`. Matching only the bulk form saw
/// nothing at all on the container this exists for.
///
/// All three are call-free and branch-free by construction, which is what lets
/// a caller treat the copy as an inert statement in the window where the old
/// buffer is stale.
pub(crate) fn copy_between(st: &HirStmt, dst: &PlaceKey, src: &PlaceKey) -> Option<CopiedPrefix> {
    match &st.kind {
        // A bulk copy's checked form reads its lengths from sources the
        // `realloc` guard does not have, so only a proven one is subsumed.
        // The range must start at zero: `preserved` is the count of leading
        // elements the deleted copy kept, and a copy from `lo` keeps
        // `hi - lo` while leaving `[0..lo]` as the allocator returned it.
        HirStmtKind::ArrayCopy(c) => (c.bounds == BulkBounds::Proven
            && starts_at_zero(&c.range)
            && place_key(&c.dst)? == *dst
            && place_key(&c.src)? == *src)
            .then(|| CopiedPrefix {
                count: (*c.range.hi).clone(),
                bounds: CopyBounds::Proven,
                first_index: FirstIndex::Zero,
            }),
        HirStmtKind::While(_) => copy_loop(st, dst, src),
        HirStmtKind::ForOf(fo) => copy_range_loop(fo, dst, src),
        _ => None,
    }
}

/// Whether a bulk range's lower bound is the literal `0` — the only shape whose
/// `hi` is a preserved *count* rather than an upper index.
fn starts_at_zero(range: &HirRangeBinary) -> bool {
    matches!(range.lo.kind, HirExprKind::IntLiteral(0))
}

/// The counter increment, whichever way the loop body spells it.
enum Bump<'a> {
    /// The body's tail expression — `{ …; i = i + 1 }`, which is how a bump
    /// without a trailing semicolon lowers.
    Tail(&'a HirExpr),
    /// A statement — `{ …; i = i + 1; }`.
    Stmt(&'a HirStmt),
}

/// `while (i < n) { dst[i] = src[i]; i = i + 1 }` — the count `n`, when the
/// body does exactly that and nothing more. The loop does not say where `i`
/// starts, so the prefix names the counter for the caller to prove
/// ([`CopiedPrefix::starts_at_slot_zero`]).
///
/// A checked access aborts when `n` passes its buffer's length, and `realloc`
/// aborts on nothing, so the prefix says which it was: a `Checked` one keeps
/// the guard in front of the `realloc` ([`CopyBounds`]).
fn copy_loop(st: &HirStmt, dst: &PlaceKey, src: &PlaceKey) -> Option<CopiedPrefix> {
    let HirStmtKind::While(w) = &st.kind else {
        return None;
    };
    let HirExprKind::CmpBinary(c) = &w.condition.kind else {
        return None;
    };
    if !matches!(c.op, CmpOp::Less) {
        return None;
    }
    let HirExprKind::Local(counter) = &c.lhs.kind else {
        return None;
    };
    let (store, bump) = match (w.body.stmts.as_slice(), w.body.result.as_ref()) {
        ([s], Some(b)) => (s, Bump::Tail(b)),
        ([s, b], None) => (s, Bump::Stmt(b)),
        _ => return None,
    };
    let HirStmtKind::Expression(store) = &store.kind else {
        return None;
    };
    let bounds = slot_copy_bounds(store, *counter, dst, src)?;
    // `counter = counter + 1`.
    let bump_expr = match bump {
        Bump::Tail(e) => e,
        Bump::Stmt(s) => match &s.kind {
            HirStmtKind::Expression(e) => e,
            _ => return None,
        },
    };
    let HirExprKind::Assign(ba) = &bump_expr.kind else {
        return None;
    };
    if lvalue_key(&ba.target)? != PlaceKey::of_local(*counter) {
        return None;
    }
    let HirExprKind::ArithBinary(add) = &ba.value.kind else {
        return None;
    };
    (matches!(add.op, ArithOp::Add)
        && add.lhs.is_local(*counter)
        && matches!(add.rhs.kind, HirExprKind::IntLiteral(1)))
    .then(|| CopiedPrefix {
        count: (*c.rhs).clone(),
        bounds,
        first_index: FirstIndex::Counter(*counter),
    })
}

/// `for (i of 0..n) { dst[i] = src[i]; }` — the count `n`, when the body does
/// exactly that and nothing more.
///
/// The range must be exclusive and start at the literal `0`: `n` is then the
/// count of leading elements the loop keeps, as for a bulk copy. The body is
/// the single store, parked either as its statement or, for a body of type
/// `Unit`, as the block's tail.
///
/// A loop that carries bounds prechecks has its accesses `Elided` only because
/// a guard sits in front of it; the fold deletes the loop together with that
/// guard, so such a copy is `Checked` and keeps one comparison before the
/// `realloc`.
fn copy_range_loop(fo: &HirForOfStmt, dst: &PlaceKey, src: &PlaceKey) -> Option<CopiedPrefix> {
    let HirForPattern::Identifier(counter) = &fo.pattern else {
        return None;
    };
    let HirExprKind::RangeBinary(range) = &fo.iterable.kind else {
        return None;
    };
    if range.inclusive || !starts_at_zero(range) {
        return None;
    }
    let store = match (fo.body.stmts.as_slice(), fo.body.result.as_deref()) {
        ([only], None) => match &only.kind {
            HirStmtKind::Expression(store) => store,
            _ => return None,
        },
        ([], Some(tail)) => tail,
        _ => return None,
    };
    let accesses = slot_copy_bounds(store, *counter, dst, src)?;
    let bounds = if fo.bounds_prechecks.is_empty() {
        accesses
    } else {
        CopyBounds::Checked
    };
    Some(CopiedPrefix {
        count: (*range.hi).clone(),
        bounds,
        first_index: FirstIndex::Zero,
    })
}

/// Whether `store` is `dst[counter] = src[counter]`, and which guard the two
/// accesses carry: the one question both loop spellings put to their body.
fn slot_copy_bounds(
    store: &HirExpr,
    counter: LocalId,
    dst: &PlaceKey,
    src: &PlaceKey,
) -> Option<CopyBounds> {
    let HirExprKind::Assign(assign) = &store.kind else {
        return None;
    };
    let HirLValue::Index {
        receiver,
        idx,
        check,
        ..
    } = &assign.target
    else {
        return None;
    };
    if place_key(receiver)? != *dst || !idx.is_local(counter) {
        return None;
    }
    let HirExprKind::Index(read) = &assign.value.kind else {
        return None;
    };
    if place_key(&read.receiver)? != *src || !read.idx.is_local(counter) {
        return None;
    }
    Some(if guards(check.value) || guards(read.check.value) {
        CopyBounds::Checked
    } else {
        CopyBounds::Proven
    })
}

/// Whether an access carries a guard the copy must keep.
///
/// A waived access carries none: the author signed for its bound, and the
/// copy had no check to keep.
fn guards(policy: BoundsCheckPolicy) -> bool {
    match policy {
        BoundsCheckPolicy::Checked => true,
        BoundsCheckPolicy::Elided | BoundsCheckPolicy::Waived => false,
    }
}

/// The freed pointer expression of a block-only `free_array`.
///
/// A free carrying a per-element cleanup is refused here rather than at the
/// call site, so no caller can forget: `realloc` moves those elements into the
/// new block instead of destroying them.
pub(crate) fn freed_ptr(st: &HirStmt) -> Option<&HirExpr> {
    match &st.kind {
        HirStmtKind::FreeArray {
            ptr,
            element_cleanup: ArrayElementCleanup::None,
        } => Some(ptr),
        _ => None,
    }
}

/// `free_array(local)` releasing the block and nothing inside it.
pub(crate) fn freed_local(st: &HirStmt) -> Option<LocalId> {
    match &freed_ptr(st)?.kind {
        HirExprKind::Local(id) => Some(*id),
        _ => None,
    }
}

/// The place a block-only `free_array` releases — the buffer-holder form of
/// [`freed_local`], which a compiler-spliced reclaim addresses at the field
/// itself rather than through a binding.
pub(crate) fn freed_place(st: &HirStmt) -> Option<PlaceKey> {
    place_key(freed_ptr(st)?)
}

/// A subtree walk that stops at the first mention of one place — a read or a
/// write, because both make the name denote something the rewrite did not
/// account for.
///
/// The write half is not symmetry for its own sake. The recogniser's proof is
/// that the old buffer survives *only* in the local it bound, so the freed
/// pointer and the pointer handed to `realloc` are the same block. A store
/// `old = <other>` between the two breaks exactly that: the stamp lowers the
/// place at the allocation site and the deleted free would have released
/// whatever the store put there — two different blocks, one leaked and one
/// released twice.
///
/// A write target is an [`HirLValue`], which the expression walk never reaches,
/// so it has to be caught here.
struct Mentions {
    found: bool,
    place: PlaceKey,
}

impl HirVisit for Mentions {
    fn visit_expr(&mut self, e: &HirExpr) {
        if place_key(e) == Some(self.place) {
            self.found = true;
        }
        if !self.found {
            walk_hir_expr(self, e);
        }
    }

    fn visit_lvalue(&mut self, lv: &HirLValue) {
        if lvalue_key(lv) == Some(self.place) {
            self.found = true;
        }
        if !self.found {
            walk_hir_lvalue(self, lv);
        }
    }
}

/// Does `st`'s subtree name the place at all?
pub(crate) fn mentions_place(st: &HirStmt, place: PlaceKey) -> bool {
    let mut mentions = Mentions {
        found: false,
        place,
    };
    walk_hir_stmt(&mut mentions, st);
    mentions.found
}

/// Does `e`'s subtree name the place at all? The expression counterpart of
/// [`mentions_place`] — a block tail and a declaration initialiser are
/// expressions, not statements, so the statement walk cannot reach them.
pub(crate) fn expr_mentions_place(e: &HirExpr, place: PlaceKey) -> bool {
    let mut mentions = Mentions {
        found: false,
        place,
    };
    mentions.visit_expr(e);
    mentions.found
}
