//! The rewrite — fold a qualified field's count into every access rooted at it.
//!
//! Only [`HirLenSource::Header`] is rewritten, and only to `Const`: a receiver
//! another pass already described more precisely keeps that description, and no
//! access ever loses a length it had.
//!
//! Entry: the qualified-field map. Exit: the stamps codegen reads.

use std::collections::HashMap;

use axle_hir_core::stamp::Reason;
use axle_hir_core::verdict::HirLenSource;

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};
use axle_hir::visitor::{walk_hir_expr_mut, walk_hir_lvalue_mut, HirVisitMut};

use axle_sema_decisions::{record, Blocker, Decision, Outcome, Subject};

use super::FieldKey;

/// Rewrite the stamp on every access rooted at a qualified field.
pub(super) struct Stamp<'a> {
    lens: &'a HashMap<FieldKey, u64>,
}

impl<'a> Stamp<'a> {
    pub(super) fn new(lens: &'a HashMap<FieldKey, u64>) -> Self {
        Self { lens }
    }

    /// The constant length of `receiver`, when it is a read of a qualified
    /// field. `SafeField` is excluded: a null-guarded receiver is a different
    /// lowering, and this pass has nothing to say about it.
    fn field_len(&self, receiver: &HirExpr) -> Option<u64> {
        let HirExprKind::Field(f) = &receiver.kind else {
            return None;
        };
        self.lens
            .get(&FieldKey {
                origin: f.origin,
                index: f.index,
            })
            .copied()
    }

    /// Fold the constant in, and file the verdict either way — a reader chasing
    /// a surviving guard needs to know whether the length was the premise that
    /// went missing. Answers the count to fold in, or `None` when the access
    /// keeps what it has; the node door repeats the `Header` test, so the rule
    /// holds for any caller.
    fn complete(&self, receiver: &HirExpr, current: HirLenSource) -> Option<u64> {
        if !matches!(current, HirLenSource::Header) {
            return None;
        }
        let node = receiver.id;
        let found = self.field_len(receiver);
        let (outcome, detail) = match found {
            Some(n) => (
                Outcome::Applied(Reason::DeclaringInitConstCount),
                format!("every write to this field allocates {n} elements"),
            ),
            None => (
                Outcome::Declined(Blocker::NoRecognisedLengthAccessor),
                "this receiver is not a field with one whole-program element count".to_string(),
            ),
        };
        record(move || Decision {
            pass: "field_len",
            function: None,
            node: Some(node),
            subject: Subject::BoundsCheck,
            outcome,
            detail,
        });
        found
    }
}

impl HirVisitMut for Stamp<'_> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        if let HirExprKind::Index(i) = &mut expr.kind {
            if let Some(count) = self.complete(&i.receiver, i.len_source) {
                i.fold_whole_program_len(count);
            }
        }
        walk_hir_expr_mut(self, expr);
    }

    fn visit_lvalue(&mut self, lvalue: &mut HirLValue) {
        if let HirLValue::Index {
            receiver,
            len_source,
            ..
        } = lvalue
        {
            if let Some(count) = self.complete(receiver, *len_source) {
                lvalue.fold_index_whole_program_len(count);
            }
        }
        walk_hir_lvalue_mut(self, lvalue);
    }
}
