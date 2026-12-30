//! Whether a store target outlives the call: the question `note` asks before it
//! marks a parameter as parked.
//!
//! A field or element of a struct value that lives in this frame is a copy the
//! callee drops; anything else is the caller's storage, a `mut` parameter included.
//! The tables it reads (`local_tys`, `params`, `trivial_structs`) belong to [`Scan`].

use axle_common::OwnershipKind;
use axle_hir_core::ids::ParamId;
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};

use super::Scan;

impl Scan<'_> {
    /// Does a write to this place survive the call?
    ///
    /// A field or element of a **struct value** local or value parameter is
    /// frame storage: `Line { src: line }` copies the caller's string into a
    /// temporary the callee reads and drops, and a trivially finalized struct
    /// releases nothing it copied. Treating that store as retention made every
    /// caller leak the whole text it parsed.
    ///
    /// Every other place is the caller's storage: a class receiver, an array,
    /// a deref, an unknown root, and a `mut` parameter, whose slot is the caller's own
    /// (`fn fill(mut l : Line, s : string) { l.src = s; }`). A struct that **does**
    /// carry a teardown owns what it holds, so it survives too.
    pub(super) fn target_outlives(&self, target: &HirLValue) -> bool {
        match target {
            HirLValue::Local(_) | HirLValue::Error => false,
            HirLValue::Param(id) => self.is_lent_to_be_written(*id),
            HirLValue::Field { receiver, .. } | HirLValue::Index { receiver, .. } => {
                !self.receiver_is_a_frame_struct_value(receiver)
            }
            HirLValue::Deref(_) => true,
        }
    }

    /// `true` when `receiver` is a struct **value** that lives in this frame
    /// and carries no teardown: a local, a value parameter, a `self` that is
    /// one, or a projection of any of those.
    fn receiver_is_a_frame_struct_value(&self, receiver: &HirExpr) -> bool {
        let receiver = receiver.peel_transparent();
        match &receiver.kind {
            HirExprKind::Local(id) => self
                .local_tys
                .get(id)
                .is_some_and(|ty| self.is_trivial_struct_value(ty)),
            HirExprKind::Param(id) => self.is_a_frame_struct_param(*id),
            HirExprKind::SelfExpr => self
                .self_param
                .is_some_and(|receiver| self.is_a_frame_struct_param(receiver)),
            HirExprKind::Field(f) | HirExprKind::SafeField(f) => {
                self.receiver_is_a_frame_struct_value(&f.receiver)
            }
            _ => false,
        }
    }

    /// `true` when `param` is a struct the call was given a copy of.
    fn is_a_frame_struct_param(&self, param: ParamId) -> bool {
        let declared = self.params.get(param.index());
        let is_a_struct = declared.is_some_and(|param| self.is_trivial_struct_value(&param.ty));
        is_a_struct && !self.is_lent_to_be_written(param)
    }

    /// `true` when `param` stands for the caller's own place.
    fn is_lent_to_be_written(&self, param: ParamId) -> bool {
        let declared = self.params.get(param.index());
        declared.is_some_and(|param| param.ownership == OwnershipKind::Mutable)
    }

    /// `true` for a struct value with no registered teardown. A class is never
    /// one (it is a pointer), and a struct that owns a heap field has a
    /// synthesised destructor, so it keeps everything it holds.
    fn is_trivial_struct_value(&self, ty: &HirType) -> bool {
        let HirType::User(tid) = ty else {
            return false;
        };
        self.trivial_structs.contains(tid)
    }
}
