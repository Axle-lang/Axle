//! The reclaim half of element-ownership instantiation: insert a per-slot drop
//! before an element store that overwrites an owned slot, and mark the stored
//! parameter as consumed.
//!
//! Split from [`crate::hir_builder::stdlib_class::instantiate::element_ownership`], which keeps the *recognition* (which
//! backing fields own strings, which callees are internal helpers) and the
//! refcount-inc rewrite. Two walkers over the same bodies, two responsibilities,
//! one file each.

use axle_hir::visitor::{walk_block_rewrite, walk_stmt_rewrite, HirStmtRewrite};
use axle_hir::{
    ArrayElementCleanup, ContainerMove, HirBlock, HirExpr, HirExprKind, HirFunction, HirIndexExpr,
    HirLValue, HirStmt, HirStmtKind, HirType, NodeBuilder, NodeIdAllocator,
};
use std::collections::HashSet;

/// Insert a [`HirStmtKind::ReclaimSlot`] before every co-own / move-in element
/// store that needs a per-slot drop, and stamp `container_move = Consumes` on
/// the source parameter of each **move-in** store (an owned `string` or an
/// owned-class element — **never** a co-owned `Shared<U>`, per the audit's
/// §11.0 correction). An owned-class move-in is consume-only: it is stamped but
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

struct ReclaimWalker<'a> {
    ids: &'a mut NodeIdAllocator,
    owned_string_fields: &'a HashSet<u32>,
    marks: &'a mut Vec<u32>,
}

impl ReclaimWalker<'_> {
    /// The reclaim disposition for a `self.<arr>[slot] = <param>` store: the
    /// per-slot cleanup to drop the displaced element on overwrite (`Some`),
    /// and whether the store *consumes* its source parameter. `None` when the
    /// store is not a move-in / co-own of an owned element (a POD copy, a
    /// buffer-to-buffer move, a non-parameter value).
    ///
    /// - `Shared<U>` element → `Some(RefcountDec)` (dec the displaced co-owner
    ///   on overwrite), **not** consumed: `insert_element_incs` inc'd the source.
    /// - owned `string` element (in a stamped generic backing) →
    ///   `Some(FreeString)`, consumed: the source moved its sole ownership
    ///   into the slot.
    /// - owned-class element (`HeapOwned<User(_)>`) → **no** reclaim, consumed:
    ///   the source pointer moves into the slot; no per-slot free (a plain class
    ///   has no dtor, so a reclaim `free` would be unmatched). The consume stamp
    ///   is read by the escape pass (`OwnershipFacts::moves_into_container`) to
    ///   keep the moved-in `new Class()` heap-resident (distinct allocations).
    /// - `Weak<U>` element → `Some(WeakDec)`, consumed: a non-owning weak has no
    ///   `WeakInc`, so the store moves it and the displaced slot is `WeakDec`'d
    ///   (never a strong dtor/free); consumed so the source's scope-exit
    ///   `WeakDec` does not double-dec the reference the slot now owns.
    fn store_disposition(
        &self,
        target: &HirLValue,
        value: &HirExpr,
    ) -> Option<(Option<ArrayElementCleanup>, bool)> {
        let HirLValue::Index {
            receiver,
            idx: _,
            check: _,
            idx_signedness: _,
            len_source: _,
        } = target
        else {
            return None;
        };
        if !matches!(value.kind, HirExprKind::Param(_)) {
            return None;
        }
        match &value.ty {
            HirType::HeapShared(_) => Some((
                Some(ArrayElementCleanup::RefcountDec(
                    value.ty.peel_class_id(),
                    Default::default(),
                )),
                false,
            )),
            HirType::String if self.receiver_is_owned_string_field(receiver) => {
                Some((Some(ArrayElementCleanup::FreeString), true))
            }
            HirType::HeapOwned(inner) if matches!(inner.as_ref(), HirType::User(_)) => {
                Some((None, true))
            }
            // Weak has no `WeakInc`, so the store MOVES the source into the slot
            // (consumed) and the displaced slot's weak is `WeakDec`'d — never a
            // strong dtor/free. The consume stops the source's scope-exit
            // `WeakDec` from double-dec'ing the one weak reference (see doc).
            HirType::HeapWeak(_) => Some((Some(ArrayElementCleanup::WeakDec), true)),
            _ => None,
        }
    }

    /// `true` when `receiver` reads a backing `string[]` field this instance
    /// owns move-in (stamped at instantiation from a monomorphised `T[]`).
    fn receiver_is_owned_string_field(&self, receiver: &HirExpr) -> bool {
        matches!(
            &receiver.kind,
            HirExprKind::Field(f) if self.owned_string_fields.contains(&f.index)
        )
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
                if let Some((cleanup, consumes)) = self.store_disposition(&a.target, &a.value) {
                    // A cleanup drops the displaced element before the store; a
                    // consume-only disposition (owned-class move-in) carries
                    // none. The consume stamp is independent of the reclaim.
                    if let Some(cleanup) = cleanup {
                        if let Some(reclaim) =
                            self.mk_reclaim_stmt(&a.target, &a.value.ty, cleanup, stmt.span)
                        {
                            out.push(reclaim);
                        }
                    }
                    if consumes {
                        if let HirExprKind::Param(pid) = a.value.kind {
                            self.marks.push(pid.0);
                        }
                    }
                }
            }
        }
        walk_stmt_rewrite(self, stmt, out);
    }
}
