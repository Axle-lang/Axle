//! Why a hot loop stays in its function, named down to the binding.
//!
//! Entry: the first premise of the admission one loop failed. Exit: one
//! variant per premise, carrying the local or the parameter that breaks it, and
//! [`LoopStays::describe`] reads it back in the body's own names, so the
//! journal line tells the author what to change and not only that the loop did
//! not move.

use axle_hir_core::ids::{LocalId, ParamId};

use axle_hir::program::HirFunction;

use crate::hir_passes::outlining::refusal::RunRefusal;

/// The premise of the admission a loop broke.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum LoopStays {
    /// A construct the new function could not stand for.
    Construct(RunRefusal),
    /// A cleanup statement names a local the loop does not declare.
    CleansUpAnOuterLocal,
    /// The loop reads the receiver and the receiver is not the caller's own
    /// object, passed first and by pointer.
    ReceiverIsNotThePointerFirst,
    /// The loop reads a receiver passed by address: the call would have to lend
    /// the caller's storage.
    ReceiverByAddress,
    /// The loop assigns several outer locals whole, of whatever type: a return
    /// carries one.
    ReassignsSeveralOuterLocals(Vec<LocalId>),
    /// The one outer local the loop assigns whole is not a plain value.
    CarriesAValueThatIsNotPlain(LocalId),
    /// The loop touches a parameter that owns something.
    OwnsAParameter(ParamId),
    /// The loop touches a parameter passed by address.
    ReadsAParameterByAddress(ParamId),
    /// The loop touches a parameter wider than 128 bits, which the two levels
    /// pass in different registers.
    TakesAWideParameter(ParamId),
    /// The loop writes an outer local that is not an array.
    WritesAnOuterLocal(LocalId),
    /// The loop reads an outer vector wider than 128 bits that is not a pure
    /// constructor over unchanging bindings.
    ReadsAWideOuterLocal(LocalId),
    /// The loop reads an outer local that owns storage.
    ReadsAnOuterLocalThatOwns(LocalId),
    /// The function holds no record of a binding the scan named.
    UnknownBinding,
    /// The loop was not found again, or its captures did not bind to
    /// parameters, when the move was applied.
    CannotBeTaken,
}

impl LoopStays {
    /// The premise, in `f`'s own names.
    pub(super) fn describe(&self, f: &HirFunction) -> String {
        let local = |id: &LocalId| {
            f.local(*id)
                .map_or_else(|| "<unnamed>".to_string(), |l| format!("`{}`", l.name))
        };
        let param = |id: &ParamId| {
            f.params
                .iter()
                .find(|p| p.id == *id)
                .map_or_else(|| "<unnamed>".to_string(), |p| format!("`{}`", p.name))
        };

        match self {
            LoopStays::Construct(construct) => construct.describe().to_string(),
            LoopStays::CleansUpAnOuterLocal => {
                "a cleanup in the loop names a local the loop does not declare".to_string()
            }
            LoopStays::ReceiverIsNotThePointerFirst => {
                "it reads the receiver, which is not the caller's own object passed first by pointer"
                    .to_string()
            }
            LoopStays::ReceiverByAddress => {
                "it reads a receiver passed by address, which the call could not lend".to_string()
            }
            LoopStays::ReassignsSeveralOuterLocals(carried) => {
                let names: Vec<String> = carried.iter().map(local).collect();
                format!(
                    "it assigns {} outer locals whole ({}), and a call returns one",
                    carried.len(),
                    names.join(", ")
                )
            }
            LoopStays::CarriesAValueThatIsNotPlain(id) => {
                format!("the outer local {} it assigns whole is not a plain value", local(id))
            }
            LoopStays::OwnsAParameter(id) => {
                format!("it touches the parameter {}, which owns what it holds", param(id))
            }
            LoopStays::ReadsAParameterByAddress(id) => {
                format!("it touches the parameter {}, passed by address", param(id))
            }
            LoopStays::TakesAWideParameter(id) => {
                format!(
                    "it touches the parameter {}, a vector wider than 128 bits that the two levels pass differently",
                    param(id)
                )
            }
            LoopStays::WritesAnOuterLocal(id) => {
                format!("it writes the outer local {}, which is not an array", local(id))
            }
            LoopStays::ReadsAWideOuterLocal(id) => {
                format!(
                    "it reads the outer vector {}, wider than 128 bits and not a pure constructor over unchanging bindings",
                    local(id)
                )
            }
            LoopStays::ReadsAnOuterLocalThatOwns(id) => {
                format!("it reads the outer local {}, which owns storage", local(id))
            }
            LoopStays::UnknownBinding => "a binding it names is not in the function".to_string(),
            LoopStays::CannotBeTaken => {
                "it was not found again, or its captures did not bind, when the move was applied"
                    .to_string()
            }
        }
    }
}
