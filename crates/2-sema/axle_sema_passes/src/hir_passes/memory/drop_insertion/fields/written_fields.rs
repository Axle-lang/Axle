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
//! A `super(..)` that is a statement of that list is a store of every field the base classes
//! declare: it completes with each one set, or null in a zeroed object, which a release skips.
//!
//! Entry: the walker at a statement of a constructor body that stores into a
//! field of `self` or builds its base. Exit: at most one entry per field on the body's frame; a
//! store nested in a branch, a loop or a `try` files nothing, which leaks the
//! field and never releases a value no raise is known to follow.

use std::collections::HashSet;

use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{FieldSlot, LeakReason, UnwindOwner};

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
    owed: Vec<FieldSlot>,
    /// The fields among them the body sets as statements of its own list.
    spine: HashSet<FieldSlot>,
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
            spine: spine_written_fields(f, &owed),
            owed,
            decisions: FieldDecisions::new(),
        }
    }

    /// The site of `field`, owed by this constructor.
    fn site(&self, field: FieldSlot) -> FieldSite {
        FieldSite {
            holder: field.origin,
            field: field.index,
            scope: FieldScope::Constructor(self.ctor),
        }
    }

    /// `true` when this constructor owes a release of `field` once it is written, and has
    /// not yet filed it.
    fn awaits(&self, field: FieldSlot) -> bool {
        self.owed.contains(&field) && self.decisions.get(&self.site(field)).is_none()
    }

    /// The fields the base classes of `class` declare that still await a release.
    fn awaited_from_a_base_of(&self, class: TypeId) -> Vec<FieldSlot> {
        let owed = self.owed.iter().copied();
        owed.filter(|field| field.origin != class && self.awaits(*field))
            .collect()
    }

    /// The entries the walk filed, as claims of constructor `ctor`.
    fn claims_filed(&self, ctor: FunctionId) -> FieldClaims<FunctionId, FieldSlot> {
        let mut claims = FieldClaims::new();
        for field in &self.owed {
            if self.decisions.get(&self.site(*field)) == Some(FieldOwner::Released) {
                claims.claim_field(ctor, *field);
            }
        }
        claims
    }

    /// The fields the verdict names that the body stores on its own list: the
    /// ones an entry is owed for.
    fn claims_proven(&self, ctor: FunctionId) -> FieldClaims<FunctionId, FieldSlot> {
        let mut claims = FieldClaims::new();
        for field in self.owed.iter().filter(|field| self.spine.contains(field)) {
            claims.claim_field(ctor, *field);
        }
        claims
    }

    /// The verdict filed for `field`.
    #[cfg(test)]
    pub(super) fn verdict(&self, field: FieldSlot) -> Option<FieldOwner> {
        self.decisions.get(&self.site(field))
    }

    /// File the declared leak of every field the verdict names that the body
    /// never stores on its own list, then close against the ones it does store
    /// there: each is owed an entry, and the ones left unfiled are returned.
    pub(super) fn close(&mut self) -> Vec<FieldSite> {
        let off_spine = FieldOwner::Leaked {
            reason: LeakReason::FieldWrittenOffSpine,
        };
        for field in self.owed.clone() {
            if self.spine.contains(&field) {
                continue;
            }
            match self.decisions.file(self.site(field), off_spine) {
                Filed::Accepted => {}
                // A release already filed here is refused by the claim check,
                // which runs first; the leak is not filed over it.
                Filed::Held => {}
            }
        }
        let owed = self
            .owed
            .iter()
            .filter(|field| self.spine.contains(field))
            .map(|field| self.site(*field));
        self.decisions.close(owed).acquired().to_vec()
    }
}

/// The fields among `owed` that `ctor` sets as statements of its own list: the ones it stores
/// into, and the ones of its base classes once it builds its base there.
fn spine_written_fields(ctor: &HirFunction, owed: &[FieldSlot]) -> HashSet<FieldSlot> {
    let Some(class) = ctor.kind.class() else {
        return HashSet::new();
    };
    let mut written = HashSet::new();
    for stmt in &ctor.body.stmts {
        match &stmt.kind {
            HirStmtKind::SuperCall(_) => {
                written.extend(owed.iter().filter(|field| field.origin != class));
            }
            kind => written.extend(StoreToSelf::of_statement(kind).map(|store| store.field)),
        }
    }
    written.retain(|field| owed.contains(field));
    written
}

/// A store into a field of `self`.
struct StoreToSelf<'a> {
    field: FieldSlot,
    receiver: &'a HirExpr,
}

impl<'a> StoreToSelf<'a> {
    fn of_statement(kind: &'a HirStmtKind) -> Option<Self> {
        match kind {
            HirStmtKind::Expression(expr) => Self::of(expr),
            _ => None,
        }
    }

    fn of(expr: &'a HirExpr) -> Option<Self> {
        let HirExprKind::Assign(assign) = &expr.kind else {
            return None;
        };
        let HirLValue::Field {
            receiver,
            index,
            origin,
            ..
        } = &assign.target
        else {
            return None;
        };
        let field = FieldSlot {
            origin: *origin,
            index: *index,
        };
        let is_on_self = matches!(receiver.kind, HirExprKind::SelfExpr);
        is_on_self.then_some(Self { field, receiver })
    }
}

impl Walker<'_> {
    /// File the release of the field `store` has just written, when the
    /// constructor owes one and the store is a statement of its own body.
    ///
    /// Called once the statement's raising sites are stamped and its displaced
    /// value released: the entry is for the raises that follow the store.
    pub(in super::super) fn file_written_field_release(&mut self, store: &HirExpr) {
        let Some(StoreToSelf { field, receiver }) = StoreToSelf::of(store) else {
            return;
        };
        if self.is_straight_line() && self.written_fields.awaits(field) {
            self.file_release_on_raise(field, receiver, store.span);
        }
    }

    /// File the release of every field the base classes declare, once `super(..)` completed as
    /// a statement of the constructor's own body.
    ///
    /// Called once the call's raising sites are stamped: when the base raises, it is the one
    /// that releases what it wrote.
    pub(in super::super) fn file_base_field_releases(&mut self, span: Span) {
        let Some(class) = self
            .written_fields
            .class
            .filter(|_| self.is_straight_line())
        else {
            return;
        };
        let built = HirExpr::new(
            self.ids.fresh(),
            span,
            HirType::heap_owned_class(class),
            HirExprKind::SelfExpr,
        );
        for field in self.written_fields.awaited_from_a_base_of(class) {
            self.file_release_on_raise(field, &built, span);
        }
    }

    /// Release `field` of `receiver` at each raise that follows.
    fn file_release_on_raise(&mut self, field: FieldSlot, receiver: &HirExpr, span: Span) {
        // The verdict named the field, so a plan that has no release for it is a
        // disagreement `check_written_fields` reports.
        let Some(plan) = self.tables.field_plan.release_on_raise(field) else {
            return;
        };
        let owned = OwnedField {
            index: field.index,
            ty: plan.ty.clone(),
            cleanup: plan.cleanup.clone(),
        };
        let mut receiver = receiver.clone();
        refresh_subtree_ids(&mut receiver, self.ids);
        let release = field_cleanup_stmts_with_receiver(
            self.ids,
            &mut self.minter,
            receiver,
            field.origin,
            span,
            &owned,
        );
        let entry = CleanupEntry::ReleaseWrittenField(release);
        if self.exits.register(entry).is_err() {
            self.report_drift();
            return;
        }
        let site = self.written_fields.site(field);
        let filed = self
            .written_fields
            .decisions
            .file(site, FieldOwner::Released);
        if filed == Filed::Held {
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
                    claim.field.index,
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
