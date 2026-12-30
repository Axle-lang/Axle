//! Which classes a call through a trait-typed receiver can reach, and the body
//! each one runs.
//!
//! A call names the slot by the trait that *declares* the method
//! (`HirCallTarget::TraitMethod { trait_id, method_index }`), but the value it
//! dispatches on is typed by the receiver's own trait. A value typed
//! `InputStream` calling `close`, which `Closeable` declares, can only hold an
//! `InputStream` declarer: the arms are the declaring trait's rows of the
//! classes that serve the receiver's trait, not every `Closeable`. Codegen's
//! `switch` and the checks that refuse an arm it could not emit (E0610) read
//! the same answer here.

use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::positions::TraitMethodIndex;
use axle_hir_core::ty::HirType;

use crate::expr::HirCallTarget;
use crate::program::HirProgram;

/// One arm of a trait dispatch: the implementing class and the body it runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TraitCallArm {
    pub class: TypeId,
    pub body: FunctionId,
}

/// What one shared dispatcher answers for: a call to slot `method_index` of
/// `slot_trait` on a receiver typed `receiver_trait`. Two receiver traits reach
/// different classes for one slot, so each gets its own dispatcher.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct TraitCallSlot {
    pub receiver_trait: TypeId,
    pub slot_trait: TypeId,
    pub method_index: TraitMethodIndex,
}

impl TraitCallSlot {
    /// The contract method the slot runs, as a call names it.
    pub fn contract(self) -> HirCallTarget {
        HirCallTarget::TraitMethod {
            trait_id: self.slot_trait,
            method_index: self.method_index,
        }
    }
}

/// A dispatch row shorter than the slot it is asked for: the row table and the
/// contract disagree, which no caller may read as "this class is unreachable".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TraitRowTooShort;

impl HirProgram {
    /// The slot `f` dispatches, when `f` is a shared dispatcher: a call to it is
    /// a call through that trait.
    pub fn slot_dispatched_by(&self, f: FunctionId) -> Option<TraitCallSlot> {
        self.trait_call_dispatchers
            .iter()
            .find(|(_, &dispatcher)| dispatcher == f)
            .map(|(&slot, _)| slot)
    }

    /// The arms of a call to slot `method_index` of `trait_id` on `receiver`,
    /// sorted by class id so the emitted `switch` has a fixed case order.
    ///
    /// A class is kept when it serves the receiver's trait (the declaring trait
    /// itself when the receiver names no trait) and, for a trait application
    /// (`Source<i32>`), bound the same arguments.
    pub fn trait_call_arms(
        &self,
        trait_id: TypeId,
        method_index: TraitMethodIndex,
        receiver: &HirType,
    ) -> Result<Vec<TraitCallArm>, TraitRowTooShort> {
        self.trait_call_classes(trait_id, receiver)
            .into_iter()
            .map(|class| {
                self.trait_dispatch_rows
                    .get(&(trait_id, class))
                    .and_then(|bodies| bodies.get(method_index.index()))
                    .map(|&body| TraitCallArm { class, body })
                    .ok_or(TraitRowTooShort)
            })
            .collect()
    }

    /// The classes a call through `trait_id` on `receiver` can reach, sorted
    /// by class id: those holding a dispatch row of `trait_id` and one of the
    /// receiver's trait (a row exists for every declarer and coercion box
    /// of a trait, so holding one is serving it) and, for a trait application,
    /// bound its arguments.
    pub fn trait_call_classes(&self, trait_id: TypeId, receiver: &HirType) -> Vec<TypeId> {
        let receiver_trait = self.receiver_trait(receiver).unwrap_or(trait_id);
        let applied = receiver.trait_args_of(trait_id);
        let mut classes: Vec<TypeId> = self
            .trait_dispatch_rows
            .keys()
            .filter(|(tid, _)| *tid == trait_id)
            .map(|(_, class)| *class)
            .filter(|&class| {
                self.trait_dispatch_rows
                    .contains_key(&(receiver_trait, class))
            })
            .filter(|&class| {
                applied.is_none_or(|args| self.serves_trait_application(class, trait_id, args))
            })
            .collect();
        classes.sort();
        classes
    }

    /// The trait a receiver's type names through its wrappers, or `None` for a
    /// receiver typed otherwise.
    pub fn receiver_trait(&self, receiver: &HirType) -> Option<TypeId> {
        receiver.peel_class_id().filter(|&id| self.is_trait(id))
    }
}
