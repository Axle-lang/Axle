//! Struct parameter passing: which `mut` struct parameters write through to the
//! caller, which read-only ones take a pointer instead of an aggregate, and the
//! address each call hands them.
//!
//! Pipeline role: a whole-program step that runs once after `bound_dispatch` has
//! settled which body a call reaches and before the safety walkers, so every
//! later pass sees the call in the shape codegen emits. Entry: a lowered,
//! instantiated `HirProgram`. Exit: every [`HirParameter::passing`] is stamped,
//! and every argument bound to a [`ParamPassing::ByAddress`] parameter of a
//! resolved callee is `&argument`, typed as the pointer the callee's slot is.
//!
//! The by-address convention is a fact of the signature alone ([`stamp`]): the
//! same answer for the body that binds the parameter, a direct call, and a trait
//! call through its contract. A struct value passed this way is the same shape a
//! `mut self` receiver already has — `&receiver`, which every analysis that
//! models an address taken already reads as a write channel — so the lending
//! needs no analysis of its own.
//!
//! A [`ParamPassing::ByReadOnlyAddress`] parameter is decided last
//! ([`read_only`]), from the body, once the lending has made every write channel
//! a `&place` the walk can see. Its call sites are not rewritten: codegen reads
//! the callee's stamp and copies the argument into storage of its own.
//!
//! A read-only parameter handed on to another read-only parameter needs no copy of
//! its own ([`forward`]): the call is stamped with the storage the function was
//! given, which nothing writes for the length of the call.
//!
//! Idempotent: the stamp is recomputed from the signature and the body, and an
//! argument that is already `&place` is not wrapped again.

mod forward;
mod lend;
mod read_only;
#[cfg(test)]
mod source_tests;
mod stamp;
mod uses;

pub(crate) use lend::AddressLender;

use axle_hir::program::HirProgram;

/// Stamp every parameter's passing, lend each by-address argument's place to its
/// callee, pass the struct parameters a body only reads by a read-only address,
/// then let a call forward such a parameter it was itself given.
pub(crate) fn run(program: &mut HirProgram) {
    let launched = stamp::run(program);
    lend::run(program);
    read_only::run(program, &launched);
    forward::run(program);
}
