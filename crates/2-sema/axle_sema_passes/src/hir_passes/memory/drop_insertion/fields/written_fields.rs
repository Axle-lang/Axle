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
//! The release is the destructor's per-field statement (`synth_destructors`), built
//! over the store's own `self`. Which fields owe it is
//! `HirFunction::unwind_owner`, decided by the kernel from the field plan; this
//! module files what that verdict names in a field decision table and
//! checks, after the walk, that the two agree.
//!
//! Entry: the walker at a statement of a constructor body that stores into a
//! field of `self`. Exit: at most one entry per field on the body's frame; a
//! store nested in a branch, a loop or a `try` files nothing, which leaks the
//! field and never releases a value no raise is known to follow.

use std::collections::HashSet;

use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::verdict::{LeakReason, UnwindOwner};

use axle_hir::build::refresh_subtree_ids;
use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};
use axle_hir::program::HirFunction;
use axle_hir::stmt::HirStmtKind;

use axle_sema_ownership::decide::{FieldClaims, FieldOwner, FieldScope, Filed};

use crate::error::SemanticError;
use crate::hir_passes::memory::drop_insertion::decision::journal::ReleaseSite;
use crate::hir_passes::memory::drop_insertion::decision::{FieldDecisions, FieldSite};
use crate::hir_passes::memory::drop_insertion::ledger::release_audit;
use crate::hir_passes::memory::drop_insertion::ledger::scope::CleanupEntry;
use crate::hir_passes::memory::drop_insertion::walk::walker::Walker;
use crate::hir_passes::synth_destructors::field_cleanup::{
    field_cleanup_stmts_with_receiver, OwnedField,
};

/// What one constructor owes the fields it writes, and what it has filed.
#[derive(Debug, Default, Clone)]
pub(in super::super) struct WrittenFields {
    /// The class the constructor builds; `None` outside a constructor.
    class: Option<TypeId>,
    /// The constructor itself.
    ctor: FunctionId,
    /// The fields `unwind_owner` names, in declaration order.
    owed: Vec<FieldIndex>,
    /// The fields the body stores into as statements of its own list.
    spine: HashSet<FieldIndex>,
    /// The verdict filed for each field the constructor owes.
    decisions: FieldDecisions,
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
            ctor: f.id,
            owed,
            spine: spine_stored_fields(f),
            decisions: FieldDecisions::new(),
        }
    }

    /// The site of field `index` of `class`, owed by this constructor.
    fn site(&self, class: TypeId, index: FieldIndex) -> FieldSite {
        FieldSite {
            holder: class,
            field: index,
            scope: FieldScope::Constructor(self.ctor),
        }
    }

    /// `true` when a store into field `index` of `origin` is one this
    /// constructor owes a release for and has not yet filed.
    fn awaits(&self, origin: TypeId, index: FieldIndex) -> bool {
        self.class == Some(origin)
            && self.owed.contains(&index)
            && self.decisions.get(&self.site(origin, index)).is_none()
    }

    /// The entries the walk filed, as claims of constructor `ctor`.
    fn claims_filed(&self, ctor: FunctionId) -> FieldClaims<FunctionId, FieldIndex> {
        let mut claims = FieldClaims::new();
        let Some(class) = self.class else {
            return claims;
        };
        for index in &self.owed {
            if self.decisions.get(&self.site(class, *index)) == Some(FieldOwner::Released) {
                claims.claim_field(ctor, *index);
            }
        }
        claims
    }

    /// The fields the verdict names that the body stores on its own list: the
    /// ones an entry is owed for.
    fn claims_proven(&self, ctor: FunctionId) -> FieldClaims<FunctionId, FieldIndex> {
        let mut claims = FieldClaims::new();
        for index in self.owed.iter().filter(|index| self.spine.contains(index)) {
            claims.claim_field(ctor, *index);
        }
        claims
    }

    /// The verdict filed for field `index` of the class under construction.
    #[cfg(test)]
    pub(super) fn verdict(&self, index: FieldIndex) -> Option<FieldOwner> {
        let class = self.class?;
        self.decisions.get(&self.site(class, index))
    }

    /// File the declared leak of every field the verdict names that the body
    /// never stores on its own list, then close against the ones it does store
    /// there: each is owed an entry, and the ones left unfiled are returned.
    pub(super) fn close(&mut self) -> Vec<FieldSite> {
        let Some(class) = self.class else {
            return Vec::new();
        };
        let off_spine = FieldOwner::Leaked {
            reason: LeakReason::FieldWrittenOffSpine,
        };
        for index in self.owed.clone() {
            if self.spine.contains(&index) {
                continue;
            }
            match self.decisions.file(self.site(class, index), off_spine) {
                Filed::Accepted => {}
                // A release already filed here is refused by the claim check,
                // which runs first; the leak is not filed over it.
                Filed::Held => {}
            }
        }
        let owed = self
            .owed
            .iter()
            .filter(|index| self.spine.contains(index))
            .map(|index| self.site(class, *index));
        self.decisions.close(owed).acquired().to_vec()
    }
}

/// The fields a constructor body stores into, as statements of its own list.
fn spine_stored_fields(f: &HirFunction) -> HashSet<FieldIndex> {
    let Some(class) = f.kind.class() else {
        return HashSet::new();
    };
    let mut stored = HashSet::new();
    for stmt in &f.body.stmts {
        let HirStmtKind::Expression(expr) = &stmt.kind else {
            continue;
        };
        let HirExprKind::Assign(assign) = &expr.kind else {
            continue;
        };
        let HirLValue::Field {
            receiver,
            index,
            origin,
            ..
        } = &assign.target
        else {
            continue;
        };
        if matches!(receiver.kind, HirExprKind::SelfExpr) && *origin == class {
            stored.insert(*index);
        }
    }
    stored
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
        // A field the plan does not prove holds a value its destructor
        // shares with another holder; the verdict named it, so this is a
        // disagreement the check below reports.
        let Some(plan) = self.tables.field_plan.lookup(*origin, *index) else {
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
        if self
            .exits
            .register(CleanupEntry::ReleaseWrittenField(release))
            .is_err()
        {
            self.report_drift();
            return;
        }
        let site = self.written_fields.site(*origin, *index);
        if self
            .written_fields
            .decisions
            .file(site, FieldOwner::Released)
            == Filed::Held
        {
            self.report_drift();
        }
    }

    /// Compare the entries the walk filed with what the constructor's verdict
    /// names, in both directions.
    ///
    /// A field filed without being named, or named but not stored by the body
    /// itself, would release a value no proof covers: an internal error. A
    /// field the verdict names, the body stores on its own list and the walk
    /// never filed is a leak, as is a named field the body writes only
    /// elsewhere, filed as [`LeakReason::FieldWrittenOffSpine`]; both are
    /// memory safe and are reported under the ownership audit.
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
        let unfiled = self.written_fields.close();
        release_audit::report_field_decisions(
            &f.name,
            ReleaseSite::Function(f.id),
            &self.written_fields.decisions,
            &unfiled,
            self.tables.types,
        );
    }
}
