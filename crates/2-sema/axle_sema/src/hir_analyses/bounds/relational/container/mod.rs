//! The container capacity tiers — one tier per fact a stdlib container's internals
//! rest on, each closed by a mechanism of its own.
//!
//! [`field_write`] is the one "which fields does this body rewrite?" walk — every
//! store form, through `self`, a self-alias or a bare binding — that the other
//! passes read. [`bare_term::binding_term`] is the one mapping from a bare
//! `Local` / `Param` read to a difference-domain term, shared by the two guard
//! recognisers in [`grow_precondition`] and [`positivity_discharge`]. [`grow`]
//! recognises a
//! capacity-setting helper and carries its transfer across the domain's blind spot
//! for a product; [`grow_precondition`] discharges the `len <= newCap` precondition
//! that transfer leaves behind. [`positivity`] proves a field `>= 1` from what is
//! stored into it, asking the callers when the store is a parameter
//! ([`positivity_discharge`]) and the local's own definitions when it is one
//! ([`positivity_local`]).

pub(crate) mod bare_term;
pub(crate) mod field_write;
pub(crate) mod grow;
pub(crate) mod grow_precondition;
pub(crate) mod positivity;
pub(crate) mod positivity_discharge;
pub(crate) mod positivity_local;
