//! The fields a raising constructor releases when it raises after writing them.
//!
//! A constructor that raises leaves the caller to free the block it obtained,
//! and the block carries no record of which fields were written: the
//! destructor cannot serve, since it would run the author's `drop()` on an
//! object never built and read fields no store reached. What can be said is
//! which stores dominate a raise. A store that is a statement of the
//! constructor's own body runs before every raise that follows it in that body,
//! so the walk files one release of the field's current value there, run on
//! raising exits only, and the scope ledger replays it on exactly the edges the
//! store dominates.
//!
//! The release is the destructor's per-field statement (`synth_dtor`), built
//! over the store's own `self`. Which fields owe it is
//! `HirFunction::unwind_owner`, decided by the kernel from the field plan; this
//! module files what that verdict names and checks, after the walk, that the
//! two agree.
//!
//! Entry: the walker at a statement of a constructor body that stores into a
//! field of `self`. Exit: at most one entry per field on the body's frame; a
//! store nested in a branch, a loop or a `try` files nothing, which leaks the
//! field and never releases a value no raise is known to follow.

use std::collections::{BTreeSet, HashSet};

use axle_hir::{
    refresh_subtree_ids, FunctionId, HirExpr, HirExprKind, HirFunction, HirLValue, HirStmtKind,
    TypeId, UnwindOwner,
};
use axle_sema_kernel::ownership::decide::{FieldClaims, LeakReason};

use crate::error::SemanticError;
use crate::hir_builder::synth_dtor::field_cleanup::{
    field_cleanup_stmts_with_receiver, OwnedField,
};
use crate::hir_passes::memory::drop_insertion::ledger::release_audit;
use crate::hir_passes::memory::drop_insertion::ledger::scope::CleanupEntry;
use crate::hir_passes::memory::drop_insertion::walk::walker::Walker;

/// What one constructor owes the fields it writes, and what it has filed.
#[derive(Debug, Default)]
pub(in super::super) struct WrittenFields {
    /// The class the constructor builds; `None` outside a constructor.
    class: Option<TypeId>,
    /// The fields `unwind_owner` names, in declaration order.
    owed: Vec<u32>,
    /// The fields the body stores into as statements of its own list.
    spine: HashSet<u32>,
    /// The fields an entry has been filed for.
    filed: BTreeSet<u32>,
}

impl WrittenFields {
    /// What `f` owes: the fields its stamped raising-path owner names, none
    /// unless the allocation releases the block.
    pub(in super::super) fn of(f: &HirFunction) -> Self {
        let owed = match &f.unwind_owner {
            Some(UnwindOwner::Allocation { fields }) => fields.clone(),
            Some(UnwindOwner::Leaked { .. }) | None => Vec::new(),
        };
        WrittenFields {
            class: f.kind.class().filter(|_| f.is_constructor()),
            owed,
            spine: spine_stored_fields(f),
            filed: BTreeSet::new(),
        }
    }

    /// `true` when a store into field `index` of `origin` is one this
    /// constructor owes a release for and has not yet filed.
    fn awaits(&self, origin: TypeId, index: u32) -> bool {
        self.class == Some(origin) && self.owed.contains(&index) && !self.filed.contains(&index)
    }

    /// The entries the walk filed, as claims of constructor `ctor`.
    fn claims_filed(&self, ctor: FunctionId) -> FieldClaims<FunctionId, u32> {
        let mut claims = FieldClaims::new();
        for index in &self.filed {
            claims.claim_field(ctor, *index);
        }
        claims
    }

    /// The fields the verdict names that the body stores on its own list: the
    /// ones an entry is owed for.
    fn claims_proven(&self, ctor: FunctionId) -> FieldClaims<FunctionId, u32> {
        let mut claims = FieldClaims::new();
        for index in self.owed.iter().filter(|index| self.spine.contains(index)) {
            claims.claim_field(ctor, *index);
        }
        claims
    }

    /// The fields the verdict names that the body never stores on its own list.
    fn written_off_spine(&self) -> impl Iterator<Item = u32> + '_ {
        self.owed
            .iter()
            .copied()
            .filter(|index| !self.spine.contains(index))
    }
}

/// The fields a constructor body stores into, as statements of its own list.
fn spine_stored_fields(f: &HirFunction) -> HashSet<u32> {
    let Some(class) = f.kind.class() else {
        return HashSet::new();
    };
    f.body
        .stmts
        .iter()
        .filter_map(|stmt| match &stmt.kind {
            HirStmtKind::Expression(expr) => Some(expr),
            _ => None,
        })
        .filter_map(|expr| match &expr.kind {
            HirExprKind::Assign(assign) => Some(&assign.target),
            _ => None,
        })
        .filter_map(|target| match target {
            HirLValue::Field {
                receiver,
                index,
                origin,
                ..
            } if matches!(receiver.kind, HirExprKind::SelfExpr) && *origin == class => Some(*index),
            _ => None,
        })
        .collect()
}

impl Walker<'_> {
    /// File the release of the field `store` has just written, when the
    /// constructor owes one and the store is a statement of its own body.
    ///
    /// Called once the statement's raising sites are stamped and its displaced
    /// value released: the entry is for the raises that follow the store.
    pub(in super::super) fn file_written_field_release(&mut self, store: &HirExpr) {
        let HirExprKind::Assign(assign) = &store.kind else {
            return;
        };
        let HirLValue::Field {
            receiver,
            index,
            origin,
            ..
        } = &assign.target
        else {
            return;
        };
        if !matches!(receiver.kind, HirExprKind::SelfExpr)
            || !self.written_fields.awaits(*origin, *index)
            || !self.is_straight_line()
        {
            return;
        }
        // A field the plan no longer proves holds a value its destructor
        // shares with another holder; the verdict named it, so this is a
        // disagreement the check below reports.
        let Some(plan) = self.field_plan.lookup(*origin, *index) else {
            return;
        };
        let field = OwnedField {
            index: *index,
            ty: plan.ty.clone(),
            cleanup: plan.cleanup.clone(),
        };
        let mut receiver = receiver.as_ref().clone();
        refresh_subtree_ids(&mut receiver, self.ids);
        let release = field_cleanup_stmts_with_receiver(
            self.ids,
            &mut self.minter,
            receiver,
            *origin,
            store.span,
            &field,
        );
        match self
            .exits
            .register(CleanupEntry::ReleaseWrittenField(release))
        {
            Ok(()) => {
                self.written_fields.filed.insert(*index);
            }
            Err(_) => self.report_drift(),
        }
    }

    /// Compare the entries the walk filed with what the constructor's verdict
    /// names, in both directions.
    ///
    /// A field filed without being named, or named but not stored by the body
    /// itself, would release a value no proof covers: an internal error. A
    /// field the verdict names, the body stores on its own list and the walk
    /// never filed is a leak, as is a named field the body writes only
    /// elsewhere ([`LeakReason::FieldWrittenOffSpine`]); both are memory safe
    /// and are traced under the ownership audit.
    pub(in super::super) fn check_written_fields(&mut self, f: &HirFunction) {
        let claimed = self.written_fields.claims_filed(f.id);
        let proven = self.written_fields.claims_proven(f.id);
        let check = claimed.verify(&proven);
        for claim in &check.claimed_not_sole {
            self.errors
                .push(SemanticError::constructor_field_release_not_named(
                    &f.name,
                    claim.field,
                    f.span,
                ));
        }
        if !release_audit::enabled() {
            return;
        }
        for claim in &check.sole_not_torn_down {
            eprintln!(
                "[own] `{}` names field #{} for release on a raise, but filed none",
                f.name, claim.field
            );
        }
        for index in self.written_fields.written_off_spine() {
            eprintln!(
                "[own] `{}` names field #{}, written off its own statement list: {:?}",
                f.name,
                index,
                LeakReason::FieldWrittenOffSpine
            );
        }
    }
}
