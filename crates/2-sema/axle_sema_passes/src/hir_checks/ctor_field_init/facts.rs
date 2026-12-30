//! The per-constructor facts the shared assignment walk is run with: which
//! required fields are proven assigned at each normal exit.
//!
//! How control flow combines assignments is not decided here — it is
//! [`AssignmentFlow`], the same walk E0010 rides. This file says what counts as
//! an assignment in a constructor and what a completion owes.

use std::collections::HashSet;

use axle_diagnostics::Span;
use axle_hir_core::ids::TypeId;

use axle_hir_core::positions::FieldIndex;

use axle_hir::expr::{HirExprKind, HirLValue, PlaceStep};
use axle_hir::program::FieldPath;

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
    /// The place at this position of [`CtorRules::required`] has been written.
    Required(usize),
    /// The inherited field at this layout index has been written.
    Inherited(FieldIndex),
    /// A `super(...)` has run.
    SuperCalled,
}

/// What a constructor owes when it completes, both halves of it.
///
/// The walk establishes both in one pass and neither derives from the other.
pub(super) struct CtorRules<'a> {
    /// The class's own places zero is not a value of (E0740).
    pub(super) required: &'a [RequiredField],
    /// The base class's name when the inherited half must not stay zero: no
    /// zero-argument base constructor exists, so a completing path that neither
    /// calls `super(...)` nor writes those fields leaves them zero.
    pub(super) super_required: Option<&'a str>,
    /// The inherited fields' layout indices, accepted in place of a `super(...)`.
    pub(super) inherited: &'a [FieldIndex],
}

/// The E0740 / E0777 half of the assignment walk.
pub(super) struct CtorFieldInit<'a> {
    class: TypeId,
    class_name: String,
    rules: CtorRules<'a>,
    reported: HashSet<usize>,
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

    /// The keys a store to `target` establishes: every owed place inside what it
    /// writes, `self.pair = …` as much as `self.pair.left = …`.
    ///
    /// An inherited field counts too: a derived constructor may initialise the
    /// base half itself instead of calling `super(...)`, as a synthesised stdlib
    /// constructor does. The store is on `self` either way.
    fn written_by(&self, target: &HirLValue) -> Vec<CtorKey> {
        let Some(written) = StoredField::of(target) else {
            return Vec::new();
        };
        let inherited = match written.path.steps.as_slice() {
            [index] if self.rules.inherited.contains(index) => Some(CtorKey::Inherited(*index)),
            _ => None,
        };
        let own = self
            .rules
            .required
            .iter()
            .enumerate()
            .filter(|(_, owed)| {
                written.declared_by == self.class && written.path.covers(&owed.path)
            })
            .map(|(position, _)| CtorKey::Required(position));
        own.chain(inherited).collect()
    }

    /// E0740 for every owed place not assigned at this exit, once per place.
    fn report_missing_fields(&mut self, span: Span, assigned: &MustAssigned<CtorKey>) {
        for (position, owed) in self.rules.required.iter().enumerate() {
            let missing = !assigned.is_assigned(&CtorKey::Required(position));
            if missing && self.reported.insert(position) {
                self.errors
                    .push(SemanticError::ctor_field_maybe_uninitialized(
                        &self.class_name,
                        &owed.name,
                        &owed.ty,
                        span,
                    ));
            }
        }
    }

    /// E0777 when this exit is reached with the base half neither constructed by
    /// a `super(...)` nor stored field by field, once per constructor.
    fn report_missing_super(&mut self, span: Span, assigned: &MustAssigned<CtorKey>) {
        let Some(base) = self.rules.super_required else {
            return;
        };
        let stored_by_hand = self
            .rules
            .inherited
            .iter()
            .all(|index| assigned.is_assigned(&CtorKey::Inherited(*index)));
        let constructed = stored_by_hand || assigned.is_assigned(&CtorKey::SuperCalled);
        if !constructed && !self.super_reported {
            self.super_reported = true;
            self.errors.push(SemanticError::ctor_missing_super_call(
                &self.class_name,
                base,
                span,
            ));
        }
    }
}

/// The field of `self` a store writes.
struct StoredField {
    /// The class that declares the outermost field.
    declared_by: TypeId,
    path: FieldPath,
}

impl StoredField {
    /// `None` for a target that is no field of `self`, or is reached through an
    /// element, a tuple or a pointer.
    fn of(target: &HirLValue) -> Option<Self> {
        let HirLValue::Field {
            receiver,
            index,
            origin,
            ..
        } = target
        else {
            return None;
        };
        let mut stored = StoredField {
            declared_by: *origin,
            path: FieldPath {
                steps: vec![*index],
            },
        };
        let mut steps = receiver.place_steps();
        for step in steps.by_ref() {
            let PlaceStep::Field(field) = step else {
                return None;
            };
            stored = StoredField {
                declared_by: field.origin,
                path: stored.path.inside_field(field.index),
            };
        }
        matches!(steps.reached().kind, HirExprKind::SelfExpr).then_some(stored)
    }
}

impl AssignmentFacts for CtorFieldInit<'_> {
    type Key = CtorKey;

    /// Only a plain store to a field of `self` and a `super(...)` define a key:
    /// `self.n += 1` reads the field first, so it proves nothing about it.
    fn definitions(&self, site: Definition<'_>) -> Vec<CtorKey> {
        match site {
            Definition::Store(target) => self.written_by(target),
            Definition::SuperCall => vec![CtorKey::SuperCalled],
            Definition::Declaration(_) | Definition::Update(_) => Vec::new(),
        }
    }

    /// A normal exit owes both halves. `span` points at the exit.
    fn completes(&mut self, span: Span, assigned: &MustAssigned<CtorKey>) {
        self.report_missing_fields(span, assigned);
        self.report_missing_super(span, assigned);
    }
}
