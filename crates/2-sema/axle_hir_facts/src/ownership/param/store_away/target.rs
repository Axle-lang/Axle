//! Whether a store target outlives the call: the question `note` asks before it
//! marks a parameter as parked.
//!
//! A field or element of a struct value that lives in this frame is a copy the
//! callee drops; anything else is the caller's storage. The tables it reads
//! (`local_tys`, `param_tys`, `trivial_structs`) belong to [`Scan`].

use axle_hir::{HirExpr, HirExprKind, HirLValue, HirType};

use crate::place::alias;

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
    /// a deref, an unknown root. A struct that **does** carry a teardown owns
    /// what it holds, so it survives too.
    pub(super) fn target_outlives(&self, target: &HirLValue) -> bool {
        match target {
            HirLValue::Local(_) | HirLValue::Param(_) | HirLValue::Error => false,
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
        let receiver = alias::peel_transparent(receiver);
        match &receiver.kind {
            HirExprKind::Local(id) => self
                .local_tys
                .get(id)
                .is_some_and(|ty| self.is_trivial_struct_value(ty)),
            HirExprKind::Param(id) => self
                .param_tys
                .get(id.0 as usize)
                .is_some_and(|ty| self.is_trivial_struct_value(ty)),
            HirExprKind::SelfExpr => self
                .self_param
                .and_then(|p| self.param_tys.get(p.0 as usize))
                .is_some_and(|ty| self.is_trivial_struct_value(ty)),
            HirExprKind::Field(f) | HirExprKind::SafeField(f) => {
                self.receiver_is_a_frame_struct_value(&f.receiver)
            }
            _ => false,
        }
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
