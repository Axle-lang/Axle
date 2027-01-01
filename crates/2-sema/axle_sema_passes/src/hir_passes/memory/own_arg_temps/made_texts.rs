//! The texts an expression makes on the way to its value.
//!
//! A text made by a call, a `+` or an `await` is a buffer of its own, and whoever reads it
//! as an operand gives it back to nobody. It takes a name like any owed operand, in the
//! same walk, so the operands written before it are still evaluated before it:
//!
//! ```text
//! show(h.n, h.rename())   ──►   let n = h.n;
//!                               let t = h.rename();
//!                               show(n, t)
//! ```
//!
//! Naming one claims nothing: `ffi_string_ownership` frees a name only where it proves the
//! buffer is the frame's. A text that turns out to be a view is a name nobody frees.
//!
//! The value a statement is made of, the one a store takes and the scrutinee of a `match`
//! keep their place: they already have a receiver.
//!
//! Entry: an expression in operand position. Exit: whether it is a text to name.

use axle_hir::expr::{HirArraySegment, HirExpr, HirExprKind};
use axle_hir::program::HirFunction;
use axle_hir::query::Probe;
use axle_hir::stmt::HirStmt;

use super::holds::HolderDuringUse;
use super::operand::Operand;
use super::Binder;

/// Whether the texts a function makes still need a name.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum MadeTexts {
    Unnamed,
    /// The body was carried from the build of the standard library, where its texts were
    /// given their releases. A second name would free them twice.
    AlreadyReleased,
}

impl MadeTexts {
    pub(super) fn of(function: &HirFunction) -> Self {
        match function.carried_body {
            true => MadeTexts::AlreadyReleased,
            false => MadeTexts::Unnamed,
        }
    }
}

impl Binder<'_> {
    /// Whether `value` may be a text made where it stands: the result of a call, of a wait
    /// or of a `+`, or a choice one of whose arms is one.
    pub(super) fn is_an_unnamed_text(&self, value: &HirExpr) -> bool {
        let is_made = |leaf: &HirExpr| {
            matches!(
                leaf.kind,
                HirExprKind::Call(_)
                    | HirExprKind::StringConcat { .. }
                    | HirExprKind::Await(_)
                    | HirExprKind::AwaitTimeout(_)
            )
        };
        self.texts == MadeTexts::Unnamed
            && value.ty.is_string()
            && value.value_leaves().into_iter().any(is_made)
    }

    /// Lift the texts made among the operands of an allocation or of an array built from
    /// others, which reads them all in order. One that makes none keeps its operands.
    pub(super) fn lift_texts_among_operands(&mut self, built: &mut HirExpr) -> Vec<HirStmt> {
        if !self.makes_an_unnamed_text(built) {
            self.name_inside_operands(built);
            return Vec::new();
        }
        let operands = Self::operands_of(built).into_iter().map(Operand::read);
        self.lift_in_order(operands.collect(), HolderDuringUse::Stays)
    }

    /// What `built` evaluates, in order.
    // Any other kind is given to the walk of its own shape.
    #[allow(clippy::wildcard_enum_match_arm)]
    fn operands_of(built: &mut HirExpr) -> Vec<&mut HirExpr> {
        match &mut built.kind {
            HirExprKind::ArenaAlloc(object) => object.args.iter_mut().collect(),
            HirExprKind::NewArray(array) => vec![&mut array.count],
            HirExprKind::ArrayRepeat { value, count, .. } => vec![value, count],
            HirExprKind::ArrayConcat { segments, .. } => segments
                .iter_mut()
                .map(HirArraySegment::inner_mut)
                .collect(),
            _ => Vec::new(),
        }
    }

    /// Whether evaluating `value` makes a text to name.
    pub(super) fn makes_an_unnamed_text(&self, value: &HirExpr) -> bool {
        value.any_expr(|node| Probe::found_when(self.is_an_unnamed_text(node)))
    }
}

#[cfg(test)]
#[path = "made_texts_tests.rs"]
mod tests;
