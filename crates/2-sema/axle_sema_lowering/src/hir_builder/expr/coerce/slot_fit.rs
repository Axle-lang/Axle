//! The shape-changing coercions a value meets at a declared slot, before any
//! assignability rule is consulted.
//!
//! Pipeline role: the one door every boundary between a lowered value and a
//! type the author wrote down goes through — a `let`, a store, a `return`, a
//! struct literal's field, an argument of a resolved or a trait-dispatched call.
//! Entry: the lowered value and the slot's type. Exit: a [`SlotFit`] saying
//! whether the value now stands in for the assignability check or still owes it.
//!
//! # Why one door
//!
//! A boundary that tried these coercions on its own would accept in one place
//! what another refuses: `let a : Show = P { .. }` boxed while `a = P { .. }`
//! was reported as a mismatch. The two coercions here never apply to the same
//! slot — a trait slot is not a function slot — so their order is immaterial and
//! fixed in one place.

use axle_hir_core::ty::HirType;

use axle_hir::expr::HirExpr;

use crate::assignability;
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::dispatch::calls;
use crate::hir_builder::expr::thin_fn::{self, Adoption};

/// What the declared slot made of the value it was offered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SlotFit {
    /// A header-less value was wrapped in the trait box the slot dispatches on.
    Boxed,
    /// A named function took the thin `extern "C"` shape the slot declares.
    ThinAdopted,
    /// A plain `new` was offered to a `Shared<T>` slot and refused. The reason
    /// has been reported and the value retyped `Error`, so no later check of the
    /// boundary adds a second diagnostic.
    PlainNewRefused,
    /// The slot is a thin `extern "C"` function type and the value cannot take
    /// it. The reason has been reported, so the generic mismatch must not be.
    ThinRefused,
    /// Neither coercion applies: the value still has to be assignable.
    Open,
}

impl SlotFit {
    /// Whether the caller skips its assignability check.
    ///
    /// A box and an adoption make the types agree, and a refusal has already
    /// named its reason; running the generic rule after any of them reports one
    /// cause twice.
    #[must_use]
    pub(crate) fn settles_assignability(self) -> bool {
        match self {
            Self::Boxed | Self::ThinAdopted | Self::ThinRefused | Self::PlainNewRefused => true,
            Self::Open => false,
        }
    }
}

/// Coerce `value` toward the declared `slot`: box a header-less value into a
/// trait slot, give a named function the thin shape a thin slot declares, or
/// refuse a plain `new` aimed at a `Shared<T>` slot.
///
/// The refusal lives here because the pointer-peeling assignability rules accept
/// that pair whenever the slot keeps a redundant owning layer, so no boundary
/// could rely on the rule set to catch it; the allocation has no refcount header
/// and the first share would read one off unrelated memory.
pub(crate) fn fit_to_declared_slot(
    ctx: &mut LowerCtx,
    value: &mut HirExpr,
    slot: &HirType,
) -> SlotFit {
    if let Some(class_id) = assignability::plain_new_into_shared(value, slot) {
        let name = ctx.pretty_type(&HirType::User(class_id));
        ctx.err(SemanticError::plain_new_into_shared(&name, value.span));
        value.ty = HirType::Error;
        return SlotFit::PlainNewRefused;
    }
    if calls::try_box_coercion(ctx, value, slot) {
        return SlotFit::Boxed;
    }
    match thin_fn::adopt_thin_fn_type(ctx, value, slot) {
        Adoption::Adopted => SlotFit::ThinAdopted,
        Adoption::Refused => SlotFit::ThinRefused,
        Adoption::NotApplicable => SlotFit::Open,
    }
}
