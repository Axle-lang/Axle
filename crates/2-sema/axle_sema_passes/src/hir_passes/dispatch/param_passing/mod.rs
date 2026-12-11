//! By-address parameter passing: which `mut` struct parameters write through to
//! the caller, and the address each call hands them.
//!
//! Pipeline role: a whole-program step that runs once after `bound_dispatch` has
//! settled which body a call reaches and before the safety walkers, so every
//! later pass sees the call in the shape codegen emits. Entry: a lowered,
//! instantiated `HirProgram`. Exit: every [`HirParameter::passing`] is stamped,
//! and every argument bound to a [`ParamPassing::ByAddress`] parameter of a
//! resolved callee is `&argument`, typed as the pointer the callee's slot is.
//!
//! The convention is a fact of the signature alone ([`stamp`]): the same answer
//! for the body that binds the parameter, a direct call, and a trait call
//! through its contract. A struct value passed this way is the same shape a
//! `mut self` receiver already has — `&receiver`, which every analysis that
//! models an address taken already reads as a write channel — so the lending
//! needs no analysis of its own.
//!
//! Idempotent: the stamp is recomputed from the signature, and an argument that
//! is already `&place` is not wrapped again.

mod lend;
#[cfg(test)]
mod source_tests;
mod stamp;

pub(crate) use lend::AddressLender;

use axle_hir::program::HirProgram;

/// Stamp every parameter's passing, then lend each by-address argument's place
/// to its callee.
pub(crate) fn run(program: &mut HirProgram) {
    stamp::run(program);
    lend::run(program);
}
