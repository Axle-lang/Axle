//! How the value entering an owning place is known: handed over, or read from
//! somewhere that keeps holding it.

use std::collections::HashSet;

use axle_common::OwnershipKind;
use axle_hir::{HirExpr, HirExprKind, HirFunction, LocalId};
use axle_hir_facts::ownership::reclaim::{clean_move_in_locals, is_fresh_owned_alloc};
use axle_hir_facts::ownership::retention::OwnershipFacts;
use axle_hir_facts::place::alias::peel_transparent;

use axle_sema_kernel::ownership::Source;

use super::places::OwningPlace;
use crate::hir_passes::memory::drop_insertion::program::returns_fresh::ReturnedStorage;

/// What is known about the values one function stores.
pub(super) struct StoredValues<'a> {
    function: &'a HirFunction,
    ownership: &'a OwnershipFacts,
    returns_fresh: &'a [ReturnedStorage],
    /// Locals holding one fresh allocation that is moved in at most once.
    clean: HashSet<u32>,
}

impl<'a> StoredValues<'a> {
    pub(super) fn of(
        function: &'a HirFunction,
        ownership: &'a OwnershipFacts,
        returns_fresh: &'a [ReturnedStorage],
    ) -> Self {
        Self {
            function,
            ownership,
            returns_fresh,
            clean: clean_move_in_locals(function, ownership),
        }
    }

    /// The source of `value`, read as the right-hand side of a store.
    ///
    /// A unique transfer is a fresh allocation or `null`, a clean temp, an `own`
    /// parameter, or a call whose callee hands its result over. Everything else
    /// is a read, and the place it reads is the second holder.
    pub(super) fn source_of(&self, value: &HirExpr) -> Source<OwningPlace> {
        let value = peel_transparent(value);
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
        if let HirExprKind::Call(call) = &value.kind {
            return if self.hands_over(&call.target) {
                Source::Moved
            } else {
                Source::Place(OwningPlace::CallResult)
            };
        }
        Source::Place(OwningPlace::read_by(value).unwrap_or(OwningPlace::Unproven))
    }

    fn hands_over(&self, target: &axle_hir::HirCallTarget) -> bool {
        self.ownership.resolve(target).is_some_and(|callee| {
            self.returns_fresh
                .get(callee as usize)
                .is_some_and(|stored| stored.caller_solely_owns())
        })
    }
}
