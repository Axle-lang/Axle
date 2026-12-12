//! The per-constructor facts the shared assignment walk is run with: which
//! required fields are proven assigned at each normal exit.
//!
//! How control flow combines assignments is not decided here — it is
//! [`AssignmentFlow`], the same walk E0010 rides. This file says what counts as
//! an assignment in a constructor and what a completion owes.

use std::collections::HashSet;

use axle_diagnostics::Span;
use axle_hir_core::ids::TypeId;

use axle_hir::expr::{HirExprKind, HirLValue};

use axle_sema_kernel::dataflow::must_assigned::MustAssigned;

use super::fields::RequiredField;
use crate::error::SemanticError;
use crate::hir_checks::flow::assignment_flow::{AssignmentFacts, Definition};

/// What a constructor path may have established.
///
/// One key type, not two walks: a `super(...)` sits in the same arms a field
/// store does, so both facts join at the same sites by the same rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum CtorKey {
    /// The field at this layout index has been written.
    Field(u32),
    /// A `super(...)` has run.
    SuperCalled,
}

/// What a constructor owes when it completes, both halves of it.
///
/// The walk establishes both in one pass and neither derives from the other.
pub(super) struct CtorRules<'a> {
    /// The class's own non-nullable heap fields (E0740).
    pub(super) required: &'a [RequiredField],
    /// The base class's name when the inherited half must not stay zero: no
    /// zero-argument base constructor exists, so a completing path that neither
    /// calls `super(...)` nor writes those fields leaves them zero.
    pub(super) super_required: Option<&'a str>,
    /// The inherited fields' layout indices, accepted in place of a `super(...)`.
    pub(super) inherited: &'a [u32],
}

/// The E0740 / E0777 half of the assignment walk.
pub(super) struct CtorFieldInit<'a> {
    class: TypeId,
    class_name: String,
    rules: CtorRules<'a>,
    reported: HashSet<u32>,
    super_reported: bool,
    errors: &'a mut Vec<SemanticError>,
}

impl<'a> CtorFieldInit<'a> {
    /// Start with nothing reported.
    pub(super) fn new(
        class: TypeId,
        class_name: String,
        rules: CtorRules<'a>,
        errors: &'a mut Vec<SemanticError>,
    ) -> Self {
        Self {
            class,
            class_name,
            rules,
            reported: HashSet::new(),
            super_reported: false,
            errors,
        }
    }

    /// The key written by `self.<index> = …`, when it is a field this
    /// constructor owes.
    ///
    /// An inherited field counts too: a derived constructor may initialise the
    /// base half itself instead of calling `super(...)`, as a synthesised stdlib
    /// constructor does. The store is on `self` either way.
    fn field_written_by(&self, target: &HirLValue) -> Option<CtorKey> {
        let HirLValue::Field {
            receiver,
            index,
            origin,
            ..
        } = target
        else {
            return None;
        };
        if !matches!(receiver.kind, HirExprKind::SelfExpr) {
            return None;
        }
        let owed = *origin == self.class || self.rules.inherited.contains(index);
        owed.then_some(CtorKey::Field(*index))
    }
}

impl AssignmentFacts for CtorFieldInit<'_> {
    type Key = CtorKey;

    /// Only a plain store to a field of `self` and a `super(...)` define a key:
    /// `self.n += 1` reads the field first, so it proves nothing about it.
    fn definition(&self, site: Definition<'_>) -> Option<CtorKey> {
        match site {
            Definition::Store(target) => self.field_written_by(target),
            Definition::SuperCall => Some(CtorKey::SuperCalled),
            Definition::Declaration(_) | Definition::Update(_) => None,
        }
    }

    /// Report every required field not yet assigned at a normal exit, once per
    /// field. `span` points at the exit.
    fn completes(&mut self, span: Span, assigned: &MustAssigned<CtorKey>) {
        for rf in self.rules.required {
            if !assigned.is_assigned(&CtorKey::Field(rf.index)) && self.reported.insert(rf.index) {
                self.errors
                    .push(SemanticError::ctor_field_maybe_uninitialized(
                        &self.class_name,
                        &rf.name,
                        &rf.ty,
                        span,
                    ));
            }
        }
        let Some(base) = self.rules.super_required else {
            return;
        };
        let inherited_written = self
            .rules
            .inherited
            .iter()
            .all(|index| assigned.is_assigned(&CtorKey::Field(*index)));
        let super_called = assigned.is_assigned(&CtorKey::SuperCalled);
        if !super_called && !inherited_written && !self.super_reported {
            self.super_reported = true;
            self.errors.push(SemanticError::ctor_missing_super_call(
                &self.class_name,
                base,
                span,
            ));
        }
    }
}
