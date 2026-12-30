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
//! question two attempts died on. `hir_passes::memory::string_acquire` answers it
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

use axle_hir_core::ids::{ParamId, TypeId};
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{AccessBytes, ArrayElementCleanup, ContainerMove};

use axle_hir::build::NodeBuilder;
use axle_hir::expr::{HirAssignExpr, HirExpr, HirExprKind, HirIndexExpr, HirLValue};
use axle_hir::program::{HirFunction, NodeIdAllocator};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_block_rewrite, walk_stmt_rewrite, HirStmtRewrite};

use super::slot_ownership::{self, SlotOwnership};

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
/// store whose displaced slot owes a release, and stamp `container_move =
/// Consumes` on the source parameter of each **move-in** store (an owned
/// `string` or an owned-class element — **never** a co-owned `Shared<U>`, whose
/// store is an inc, not a move). The reclaim follows the element's own
/// classification: an owned class that declares a destructor or carries a heap
/// field owes `DtorThenFree`, one that owns nothing owes none (an unmatched
/// `free` would corrupt). The caller applies this under the same gate as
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
    owned_string_fields: &HashSet<FieldIndex>,
    trait_ids: &HashSet<TypeId>,
) {
    let mut consumed: Vec<ParamId> = Vec::new();
    {
        let mut walker = ReclaimWalker {
            ids,
            owned_string_fields,
            trait_ids,
            consumed: &mut consumed,
        };
        walker.rewrite_block(&mut new_fn.body);
    }
    // Applied after the body walk released its borrow: a consumed source is a
    // move-in store's parameter, marked so the E0501 consume site rejects a
    // later read of it in *user* code (the carried body itself is never
    // ownership-checked — `ownership::check` skips `carried_body`).
    for source in consumed {
        if let Some(p) = new_fn.params.get_mut(source.index()) {
            p.set_container_move(ContainerMove::Consumes);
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
    owned_string_fields: &HashSet<FieldIndex>,
    trait_ids: &HashSet<TypeId>,
) {
    let mut walker = ResolveWalker {
        ids,
        owned_string_fields,
        trait_ids,
    };
    walker.rewrite_block(&mut new_fn.body);
}

struct ResolveWalker<'a> {
    ids: &'a mut NodeIdAllocator,
    owned_string_fields: &'a HashSet<FieldIndex>,
    trait_ids: &'a HashSet<TypeId>,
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
        let receiver: &HirExpr = &slot.receiver;
        let Some(cleanup) = slot_ownership::cleanup(
            &place.ty,
            receiver,
            self.owned_string_fields,
            self.trait_ids,
        ) else {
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
        axle_hir::build::refresh_subtree_ids(&mut receiver, self.ids);
        axle_hir::build::refresh_subtree_ids(&mut idx, self.ids);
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
                    bytes: AccessBytes::default(),
                },
                value: Box::new(value),
            }),
        );
        HirStmt::new(HirStmtKind::Expression(assign), span)
    }
}

/// The parameter a store's incoming element comes from, or `None` when the
/// source disqualifies the store from the reclaim rewrite entirely.
///
/// **This predicate is the whole safety argument of the rewrite. Widening it
/// is a use-after-free.** Two independent reasons hold it where it is:
///
/// * *Nothing the source reads may be freed first.* The `ReclaimSlot`
///   [`ReclaimWalker`] inserts runs **before** the store and releases whatever
///   `receiver[idx]` currently holds. A source that could reach that same slot
///   — another index read, a field read, the return of a call — would be
///   released before the store got to read it, and the store would then write
///   a pointer into freed memory. A bare parameter cannot: it is a value the
///   function was handed at entry, and evaluating it goes nowhere near the
///   container.
/// * *The move has to be attestable.* [`Acquire::Move`] records the
///   consumption as `container_move` on a `HirParameter`. A source that is not
///   a parameter has no slot for that stamp, so the move would happen and
///   never be attested — and the caller would go on to release a value the
///   container now owns.
///
/// Returning the parameter rather than a `bool` is deliberate: the caller
/// cannot obtain a "yes" without the evidence that made it one, so the two
/// cannot drift apart (CONV-015).
///
/// `axle_codegen`'s `axle_codegen_lowering::mem::reclaim_slot` lowers the node this pass
/// stamps and has no way to re-check any of the above — it transcribes the
/// disposition sema decided (CONV-001). The guarantee lives here alone.
fn movable_source(value: &HirExpr) -> Option<ParamId> {
    let HirExprKind::Param(pid) = value.kind else {
        return None;
    };
    Some(pid)
}

/// What one `self.<arr>[slot] = <param>` store does to the slot it writes.
struct StoreDisposition {
    /// The release the displaced element owes, or `None` when it owes none —
    /// a value-laid-out or handle element whose slot owns no allocation.
    cleanup: Option<ArrayElementCleanup>,
    /// How the container takes hold of the incoming element.
    acquire: Acquire,
    /// The parameter the incoming element comes from — the evidence
    /// [`movable_source`] produced, and where an [`Acquire::Move`] stamp lands.
    source: ParamId,
}

struct ReclaimWalker<'a> {
    ids: &'a mut NodeIdAllocator,
    owned_string_fields: &'a HashSet<FieldIndex>,
    trait_ids: &'a HashSet<TypeId>,
    /// The parameters a store moved into the container.
    consumed: &'a mut Vec<ParamId>,
}

impl ReclaimWalker<'_> {
    /// The disposition for a `self.<arr>[slot] = <param>` store: the per-slot
    /// cleanup that drops the displaced element, and whether the store
    /// *consumes* its source parameter. `None` when the store is not a move-in
    /// or co-own of an owned element, and `None` before that when
    /// [`movable_source`] disqualifies the store outright.
    ///
    /// The cleanup comes from [`slot_ownership::cleanup`]; only the acquisition is
    /// decided here, and it follows the element type:
    ///
    /// - `Shared<U>` → [`Acquire::CoOwned`]: `insert_element_incs` already inc'd
    ///   the source.
    /// - `string` → [`Acquire::Move`]: the container takes the payload it was
    ///   handed. Sole ownership is the caller's guarantee
    ///   (`hir_passes::memory::string_acquire` clones the argument whenever its
    ///   source survives the call), not an assumption made here.
    /// - owned class → [`Acquire::Move`], with the cleanup its own
    ///   classification owes. The consume stamp is read by the escape pass
    ///   (`OwnershipFacts::moves_into_container`) to keep the moved-in
    ///   `new Class()` heap-resident.
    /// - `Weak<U>` → [`Acquire::Move`]: a non-owning weak has no `WeakInc`, so
    ///   the store moves it; consumed so the source's scope-exit `WeakDec` does
    ///   not double-dec the reference the slot now owns.
    fn store_disposition(&self, target: &HirLValue, value: &HirExpr) -> Option<StoreDisposition> {
        let HirLValue::Index { receiver, .. } = target else {
            return None;
        };
        let source = movable_source(value)?;
        let ownership = slot_ownership::classify(
            &value.ty,
            receiver,
            self.owned_string_fields,
            self.trait_ids,
        );
        let (cleanup, acquire) = match ownership {
            SlotOwnership::Unowned => return None,
            // `insert_element_incs` already inc'd the source, so nothing is owed
            // here beyond releasing what the store displaces.
            SlotOwnership::CoOwned(cleanup) => (Some(cleanup), Acquire::CoOwned),
            // The container takes the payload it was handed; sole ownership is
            // `string_acquire`'s guarantee, which clones whenever the source
            // survives the call. The escape pass also reads the consume stamp to
            // keep a moved-in `new Class()` heap-resident.
            SlotOwnership::Moved(cleanup) => (cleanup, Acquire::Move),
        };
        Some(StoreDisposition {
            cleanup,
            acquire,
            source,
        })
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
            ..
        } = target
        else {
            return None;
        };
        let mut recv_clone = (**receiver).clone();
        let mut idx_clone = (**idx).clone();
        axle_hir::build::refresh_subtree_ids(&mut recv_clone, self.ids);
        axle_hir::build::refresh_subtree_ids(&mut idx_clone, self.ids);
        let place = self.build_expr(
            span,
            value_ty.clone(),
            HirExprKind::Index(HirIndexExpr {
                receiver: Box::new(recv_clone),
                idx: Box::new(idx_clone),
                idx_signedness: *idx_signedness,
                check: *check,
                len_source: *len_source,
                bytes: AccessBytes::default(),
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
                self.place_store(&a.target, &a.value, stmt.span, out);
            }
        }
        walk_stmt_rewrite(self, stmt, out);
    }

    /// A store spelled as the enclosing block's **value** (`{ data[i] = v }`)
    /// is not a statement, so [`walk_stmt_rewrite`] never reaches it and its
    /// reclaim would be skipped. The sibling is prepended to the statements the
    /// value expression already follows, which is the order a statement-position
    /// store gets.
    fn rewrite_block_result(&mut self, block: &mut HirBlock) {
        let span = block.span;
        let mut out = Vec::new();
        if let Some(result) = block.result.as_ref() {
            if let HirExprKind::Assign(a) = &result.kind {
                self.place_store(&a.target, &a.value, span, &mut out);
            }
        }
        block.stmts.append(&mut out);
    }
}

impl ReclaimWalker<'_> {
    /// The whole effect of a store into an element slot: prepend the reclaim the
    /// displaced element owes, and record the move-in source whose parameter
    /// [`insert_reclaim_and_mark_moves`] stamps `Consumes`.
    ///
    /// A cleanup drops the displaced element before the store. The acquisition is
    /// independent of it: a co-owned element was already inc'd by
    /// [`super::element_ownership::insert_element_incs`], a move-in one is taken
    /// from the caller.
    fn place_store(
        &mut self,
        target: &HirLValue,
        value: &HirExpr,
        span: axle_diagnostics::Span,
        out: &mut Vec<HirStmt>,
    ) {
        let Some(store) = self.store_disposition(target, value) else {
            return;
        };
        if let Some(cleanup) = store.cleanup {
            if let Some(reclaim) = self.mk_reclaim_stmt(target, &value.ty, cleanup, span) {
                out.push(reclaim);
            }
        }
        match store.acquire {
            Acquire::Move => self.consumed.push(store.source),
            Acquire::CoOwned => {}
        }
    }
}
