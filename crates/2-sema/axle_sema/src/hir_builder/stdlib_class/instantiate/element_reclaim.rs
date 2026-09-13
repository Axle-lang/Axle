//! The reclaim half of element-ownership instantiation: insert a per-slot drop
//! before an element store that overwrites an owned slot, and settle **how the
//! container acquires** the element that store hands it.
//!
//! A container acquires its own reference to every element it keeps and never
//! takes the caller's. The acquisition operation follows the element type:
//!
//! | element | acquisition |
//! |---|---|
//! | `Shared<U>` | a `RefcountInc` (`element_ownership::insert_element_incs`) |
//! | `string` / owned class / `Weak<U>` | a move — the source binding is consumed |
//!
//! **A move is sound here only because the caller guarantees sole ownership.**
//! The callee cannot know whether the caller's source was aliased — that is the
//! question two attempts died on. `hir_passes::container_acquire` answers it
//! upstream: at every call site whose parameter is stamped
//! `ContainerMove::Consumes`, it clones the argument when its source survives
//! the call and leaves a dying temporary bare. So the payload reaching this
//! store has no other owner, which is what makes both the store *and* the
//! per-slot free of the displaced element unambiguous.
//!
//! [`resolve_slot_releases`] serves the case a store cannot: a container that
//! *retires* a slot without writing to it. The source spells it
//! `releaseSlot(arr, i)` ([`crate::hir_builder::stmt::release_slot`]), which
//! arrives with its disposition undecided because the template body's element
//! was a type parameter; this is where the type is concrete.
//!
//! Split from [`crate::hir_builder::stdlib_class::instantiate::element_ownership`], which keeps the *recognition* (which
//! backing fields own strings, which callees are internal helpers) and the
//! refcount-inc rewrite. Two walkers over the same bodies, two responsibilities,
//! one file each.

use std::collections::HashSet;

use axle_hir::visitor::{walk_block_rewrite, walk_stmt_rewrite, HirStmtRewrite};
use axle_hir::{
    ArrayElementCleanup, ContainerMove, HirAssignExpr, HirBlock, HirExpr, HirExprKind, HirFunction,
    HirIndexExpr, HirLValue, HirStmt, HirStmtKind, HirType, NodeBuilder, NodeIdAllocator,
};

/// How the container takes hold of the element a `self.<arr>[i] = <param>`
/// store hands it. A named pair rather than a `bool`, so the answer reads at
/// the site (CONV-015).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Acquire {
    /// The source is moved in: its binding is consumed, so a later user read
    /// fires E0501 and the caller emits no release of its own.
    Move,
    /// Already acquired by `element_ownership::insert_element_incs`' inc; the
    /// caller keeps its own reference and nothing is owed here.
    CoOwned,
}

/// Insert a [`HirStmtKind::ReclaimSlot`] before every co-own / move-in element
/// store that needs a per-slot drop, and stamp `container_move = Consumes` on
/// the source parameter of each **move-in** store (an owned `string` or an
/// owned-class element — **never** a co-owned `Shared<U>`, whose store is an
/// inc, not a move). An owned-class move-in is consume-only: it is stamped but
/// gets no reclaim (a plain class has no destructor to run on the displaced
/// slot). The caller applies this under the same gate as
/// [`insert_element_incs`] (public mutator only), so the reclaim never fires in
/// a rehash/grow helper where the displaced element is a *move*, not a drop.
///
/// `owned_string_fields` holds the layout indices of this instance's backing
/// `string[]` fields (a template `T[]` monomorphised to `string[]`); a string
/// store only reclaims + consumes when its receiver is one of these, bounding
/// the string-teardown blast radius to genuine generic element backings.
pub(super) fn insert_reclaim_and_mark_moves(
    new_fn: &mut HirFunction,
    ids: &mut NodeIdAllocator,
    owned_string_fields: &HashSet<u32>,
) {
    let mut marks: Vec<u32> = Vec::new();
    {
        let mut walker = ReclaimWalker {
            ids,
            owned_string_fields,
            marks: &mut marks,
        };
        walker.rewrite_block(&mut new_fn.body);
    }
    // Applied after the body walk released its borrow: a consumed source is a
    // move-in store's parameter, marked so the E0501 consume site rejects a
    // later read of it in *user* code (the carried body itself is never
    // ownership-checked — `ownership::check` skips `carried_body`).
    for pid in marks {
        if let Some(p) = new_fn.params.get_mut(pid as usize) {
            p.container_move = ContainerMove::Consumes;
        }
    }
}

/// Fill in the disposition of every source-spelled `releaseSlot` in `new_fn`
/// from its now-concrete element type, and append the store that clears the
/// slot.
///
/// Runs **before** [`insert_reclaim_and_mark_moves`], which is what
/// discriminates the two: a `ReclaimSlot` already in the body came from the
/// source, and every one that pass inserts is born resolved. Provenance rather
/// than a marker value, so no encoding is reserved.
///
/// An element that owns nothing drops the statement — the clear would overwrite
/// a live POD value.
pub(super) fn resolve_slot_releases(
    new_fn: &mut HirFunction,
    ids: &mut NodeIdAllocator,
    owned_string_fields: &HashSet<u32>,
) {
    let mut walker = ResolveWalker {
        ids,
        owned_string_fields,
    };
    walker.rewrite_block(&mut new_fn.body);
}

struct ResolveWalker<'a> {
    ids: &'a mut NodeIdAllocator,
    owned_string_fields: &'a HashSet<u32>,
}

impl NodeBuilder for ResolveWalker<'_> {
    fn node_ids(&mut self) -> &mut NodeIdAllocator {
        self.ids
    }
}

impl HirStmtRewrite for ResolveWalker<'_> {
    fn rewrite_block(&mut self, block: &mut HirBlock) {
        walk_block_rewrite(self, block);
    }

    fn rewrite_stmt(&mut self, stmt: HirStmt, out: &mut Vec<HirStmt>) {
        let HirStmtKind::ReclaimSlot {
            place,
            cleanup: ArrayElementCleanup::None,
        } = &stmt.kind
        else {
            walk_stmt_rewrite(self, stmt, out);
            return;
        };
        let HirExprKind::Index(slot) = &place.kind else {
            return;
        };
        let Some(cleanup) = element_cleanup(&place.ty, &slot.receiver, self.owned_string_fields)
        else {
            return;
        };
        out.push(HirStmt::new(
            HirStmtKind::ReclaimSlot {
                place: place.clone(),
                cleanup,
            },
            stmt.span,
        ));
        // The clear is not optional: left holding a freed pointer, the slot
        // would be freed a second time by the reclaim ahead of the next store
        // into it.
        out.push(self.clear_stmt(place, slot, stmt.span));
    }
}

impl ResolveWalker<'_> {
    /// `<slot> = null`, addressing the same slot as `place` through a fresh copy
    /// of its receiver and index (program-wide node-id uniqueness).
    fn clear_stmt(
        &mut self,
        place: &HirExpr,
        slot: &HirIndexExpr,
        span: axle_diagnostics::Span,
    ) -> HirStmt {
        let mut receiver = (*slot.receiver).clone();
        let mut idx = (*slot.idx).clone();
        axle_hir::refresh_subtree_ids(&mut receiver, self.ids);
        axle_hir::refresh_subtree_ids(&mut idx, self.ids);
        // Built rather than lowered: the null is typed as the element's own
        // nullable, which the strict nullable policy would not let the source
        // spell against a type parameter.
        let value = self.build_expr(
            span,
            HirType::Nullable(Box::new(place.ty.clone())),
            HirExprKind::NullLiteral,
        );
        let assign = self.build_expr(
            span,
            place.ty.clone(),
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Index {
                    receiver: Box::new(receiver),
                    idx: Box::new(idx),
                    idx_signedness: slot.idx_signedness,
                    check: slot.check,
                    len_source: slot.len_source,
                },
                value: Box::new(value),
            }),
        );
        HirStmt::new(HirStmtKind::Expression(assign), span)
    }
}

/// What the slot owes for an element of type `elem`, `receiver` being the backing
/// array it sits in.
///
/// The single table: [`ReclaimWalker::store_disposition`] reads it for a
/// displaced element and [`resolve_slot_releases`] for a retired one, so a clear
/// releases exactly what a store into the same slot would have.
#[derive(Clone, PartialEq, Eq)]
enum SlotOwnership {
    /// Nothing to release — a POD element, or a `string` sitting in a buffer this
    /// instance does not own move-in.
    Unowned,
    /// The slot holds one count of a shared reference.
    CoOwned(ArrayElementCleanup),
    /// A single owner was moved into the slot, with the release it owes — `None`
    /// for a plain class, which has no destructor, so a `free` here would be
    /// unmatched by any construction.
    Moved(Option<ArrayElementCleanup>),
}

/// Classify `elem`. Exhaustive on purpose (CONV-003): this is where a type's
/// ownership is decided, so a new `HirType` that owns something must fail to
/// compile here rather than fall through to "releases nothing" — a wildcard would
/// turn a new owning type into a silent leak.
fn slot_ownership(
    elem: &HirType,
    receiver: &HirExpr,
    owned_string_fields: &HashSet<u32>,
) -> SlotOwnership {
    match elem {
        HirType::HeapShared(_) => SlotOwnership::CoOwned(ArrayElementCleanup::RefcountDec(
            elem.peel_class_id(),
            Default::default(),
        )),
        // Bounded to the backing fields stamped at instantiation, so a user's own
        // `string[]` is never walked as a container's element storage.
        HirType::String if backs_owned_strings(receiver, owned_string_fields) => {
            SlotOwnership::Moved(Some(ArrayElementCleanup::FreeString))
        }
        // A weak has no `WeakInc`, so the store moves it; the displaced slot is
        // `WeakDec`'d, never torn down as a strong owner.
        HirType::HeapWeak(_) => SlotOwnership::Moved(Some(ArrayElementCleanup::WeakDec)),
        // A heap-owned **class** moves in and its slot runs no destructor, so it
        // owes no per-slot release. Any other `HeapOwned` payload is not an
        // element shape a container instantiates, and falls to the group below.
        HirType::HeapOwned(inner) if matches!(inner.as_ref(), HirType::User(_)) => {
            SlotOwnership::Moved(None)
        }
        HirType::String
        | HirType::I8
        | HirType::I16
        | HirType::I32
        | HirType::I64
        | HirType::U8
        | HirType::U16
        | HirType::U32
        | HirType::U64
        | HirType::F32
        | HirType::F64
        | HirType::Bool
        | HirType::Char
        | HirType::Unit
        | HirType::HeapOwned(_)
        | HirType::ArenaRef(_, _)
        | HirType::Borrow(_)
        | HirType::Ptr(_)
        | HirType::Array { .. }
        | HirType::Tuple(_)
        | HirType::Function(_)
        | HirType::Task(_)
        | HirType::Future(_)
        | HirType::Nullable(_)
        | HirType::Range(_)
        | HirType::Vec { .. }
        | HirType::User(_)
        | HirType::TypeParam(_)
        | HirType::Error => SlotOwnership::Unowned,
    }
}

/// The release `elem` owes when its slot is cleared, or `None` when the slot owns
/// nothing to release.
fn element_cleanup(
    elem: &HirType,
    receiver: &HirExpr,
    owned_string_fields: &HashSet<u32>,
) -> Option<ArrayElementCleanup> {
    match slot_ownership(elem, receiver, owned_string_fields) {
        SlotOwnership::Unowned => None,
        SlotOwnership::CoOwned(cleanup) => Some(cleanup),
        SlotOwnership::Moved(cleanup) => cleanup,
    }
}

/// `true` when `receiver` reads a backing `string[]` field this instance owns
/// move-in. Bounds the string-teardown blast radius to genuine generic element
/// backings.
fn backs_owned_strings(receiver: &HirExpr, owned_string_fields: &HashSet<u32>) -> bool {
    matches!(
        &receiver.kind,
        HirExprKind::Field(f) if owned_string_fields.contains(&f.index)
    )
}

struct ReclaimWalker<'a> {
    ids: &'a mut NodeIdAllocator,
    owned_string_fields: &'a HashSet<u32>,
    marks: &'a mut Vec<u32>,
}

impl ReclaimWalker<'_> {
    /// The disposition for a `self.<arr>[slot] = <param>` store: the per-slot
    /// cleanup that drops the displaced element, and whether the store
    /// *consumes* its source parameter. `None` when the store is not a move-in
    /// or co-own of an owned element.
    ///
    /// The cleanup comes from [`element_cleanup`]; only the acquisition is
    /// decided here, and it follows the element type:
    ///
    /// - `Shared<U>` → [`Acquire::CoOwned`]: `insert_element_incs` already inc'd
    ///   the source.
    /// - `string` → [`Acquire::Move`]: the container takes the payload it was
    ///   handed. Sole ownership is the caller's guarantee
    ///   (`hir_passes::container_acquire` clones the argument whenever its
    ///   source survives the call), not an assumption made here.
    /// - owned class → [`Acquire::Move`], no cleanup. The consume stamp is read
    ///   by the escape pass (`OwnershipFacts::moves_into_container`) to keep the
    ///   moved-in `new Class()` heap-resident.
    /// - `Weak<U>` → [`Acquire::Move`]: a non-owning weak has no `WeakInc`, so
    ///   the store moves it; consumed so the source's scope-exit `WeakDec` does
    ///   not double-dec the reference the slot now owns.
    fn store_disposition(
        &self,
        target: &HirLValue,
        value: &HirExpr,
    ) -> Option<(Option<ArrayElementCleanup>, Acquire)> {
        let HirLValue::Index { receiver, .. } = target else {
            return None;
        };
        if !matches!(value.kind, HirExprKind::Param(_)) {
            return None;
        }
        match slot_ownership(&value.ty, receiver, self.owned_string_fields) {
            SlotOwnership::Unowned => None,
            // `insert_element_incs` already inc'd the source, so nothing is owed
            // here beyond releasing what the store displaces.
            SlotOwnership::CoOwned(cleanup) => Some((Some(cleanup), Acquire::CoOwned)),
            // The container takes the payload it was handed. Sole ownership is
            // the caller's guarantee — `hir_passes::container_acquire` clones the
            // argument whenever its source survives the call — not an assumption
            // made here. The consume stamp is also read by the escape pass
            // (`OwnershipFacts::moves_into_container`) to keep a moved-in
            // `new Class()` heap-resident.
            SlotOwnership::Moved(cleanup) => Some((cleanup, Acquire::Move)),
        }
    }

    /// Build the `ReclaimSlot` reading the same `receiver[idx]` the store
    /// writes. `receiver` / `idx` are deep-cloned with a fresh node-id range
    /// (program-wide id uniqueness) and carry the store's stamped signedness /
    /// bounds policy so the reclaim addresses the identical slot.
    fn mk_reclaim_stmt(
        &mut self,
        target: &HirLValue,
        value_ty: &HirType,
        cleanup: ArrayElementCleanup,
        span: axle_diagnostics::Span,
    ) -> Option<HirStmt> {
        let HirLValue::Index {
            receiver,
            idx,
            idx_signedness,
            check,
            len_source,
        } = target
        else {
            return None;
        };
        let mut recv_clone = (**receiver).clone();
        let mut idx_clone = (**idx).clone();
        axle_hir::refresh_subtree_ids(&mut recv_clone, self.ids);
        axle_hir::refresh_subtree_ids(&mut idx_clone, self.ids);
        let place = self.build_expr(
            span,
            value_ty.clone(),
            HirExprKind::Index(HirIndexExpr {
                receiver: Box::new(recv_clone),
                idx: Box::new(idx_clone),
                idx_signedness: *idx_signedness,
                check: *check,
                len_source: *len_source,
            }),
        );
        Some(HirStmt::new(
            HirStmtKind::ReclaimSlot { place, cleanup },
            span,
        ))
    }
}

impl NodeBuilder for ReclaimWalker<'_> {
    fn node_ids(&mut self) -> &mut NodeIdAllocator {
        self.ids
    }
}

impl HirStmtRewrite for ReclaimWalker<'_> {
    fn rewrite_block(&mut self, block: &mut HirBlock) {
        walk_block_rewrite(self, block);
    }

    fn rewrite_stmt(&mut self, stmt: HirStmt, out: &mut Vec<HirStmt>) {
        if let HirStmtKind::Expression(e) = &stmt.kind {
            if let HirExprKind::Assign(a) = &e.kind {
                if let Some((cleanup, acquire)) = self.store_disposition(&a.target, &a.value) {
                    // A cleanup drops the displaced element before the store; a
                    // move-only disposition (owned-class) carries none. The
                    // acquisition is independent of the reclaim.
                    if let Some(cleanup) = cleanup {
                        if let Some(reclaim) =
                            self.mk_reclaim_stmt(&a.target, &a.value.ty, cleanup, stmt.span)
                        {
                            out.push(reclaim);
                        }
                    }
                    match acquire {
                        Acquire::Move => {
                            if let HirExprKind::Param(pid) = a.value.kind {
                                self.marks.push(pid.0);
                            }
                        }
                        Acquire::CoOwned => {}
                    }
                }
            }
        }
        walk_stmt_rewrite(self, stmt, out);
    }
}
