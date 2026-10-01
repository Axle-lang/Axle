//! The container capacity tiers — one tier per fact a stdlib container's internals
//! rest on, each closed by a mechanism of its own.
//!
//! [`grow`] recognises a capacity-setting helper and carries its transfer across
//! the domain's blind spot for a product; [`grow_precondition`] discharges the
//! `len <= newCap` precondition that transfer leaves behind. [`positivity`] proves
//! a field `>= 1` from what is stored into it, asking the callers when the store is
//! a parameter ([`positivity_discharge`]) and the local's own definitions when it
//! is one ([`positivity_local`]).

pub(crate) mod grow;
pub(crate) mod grow_precondition;
pub(crate) mod positivity;
pub(crate) mod positivity_discharge;
pub(crate) mod positivity_local;
