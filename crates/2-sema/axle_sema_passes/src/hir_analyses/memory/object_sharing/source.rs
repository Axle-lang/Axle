//! How the value entering an owning place is known: handed over, or read from
//! somewhere that keeps holding it.

use std::collections::HashSet;

use axle_common::OwnershipKind;
use axle_hir_core::ids::LocalId;

use axle_hir::expr::{HirExpr, HirExprKind, StorageOrigin};
use axle_hir::program::HirFunction;

use axle_sema_facts::ownership::reclaim::{clean_move_in_locals, is_fresh_owned_alloc};
use axle_sema_ownership::sharing::Source;

use super::places::OwningPlace;
use crate::hir_analyses::memory::CalleeReturns;

/// What is known about the values one function stores.
pub(super) struct StoredValues<'a> {
    function: &'a HirFunction,
    /// What each call hands its caller — the answer `drop_insertion` reads, so
    /// a store is a unique transfer here exactly when the caller's release of
    /// the same call is owed there.
    callees: CalleeReturns<'a>,
    /// Locals holding one fresh allocation that is moved in at most once.
    clean: HashSet<u32>,
}

impl<'a> StoredValues<'a> {
    pub(super) fn of(function: &'a HirFunction, callees: CalleeReturns<'a>) -> Self {
        Self {
            function,
            callees,
            clean: clean_move_in_locals(function, callees.facts),
        }
    }

    /// The source of `value`, read as the right-hand side of a store.
    ///
    /// A unique transfer is a fresh allocation or `null`, a clean temp, an `own`
    /// parameter, or a call whose callee hands its result over. Everything else
    /// is a read, and the place it reads is the second holder.
    pub(super) fn source_of(&self, value: &HirExpr) -> Source<OwningPlace> {
        let value = value.peel_transparent();
        if is_fresh_owned_alloc(value) || matches!(value.kind, HirExprKind::NullLiteral) {
            return Source::Fresh;
        }
        if let HirExprKind::Local(LocalId(id)) = &value.kind {
            if self.clean.contains(id) {
                return Source::Moved;
            }
        }
        if let HirExprKind::Param(id) = &value.kind {
            let owned = self
                .function
                .params
                .iter()
                .any(|p| p.id == *id && p.ownership == OwnershipKind::Owned);
            if owned {
                return Source::Moved;
            }
        }
        if let StorageOrigin::Call(call) = value.storage_origin() {
            return if self.callees.hands_over(&call.target) {
                Source::Moved
            } else {
                Source::Place(OwningPlace::CallResult)
            };
        }
        Source::Place(OwningPlace::read_by(value).unwrap_or(OwningPlace::Unproven))
    }
}
