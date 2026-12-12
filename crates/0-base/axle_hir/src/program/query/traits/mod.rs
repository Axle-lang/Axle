//! Questions about traits: which traits a class reaches, the edges it writes,
//! whether it conforms structurally, which body it runs for a slot, and which
//! classes a call through a trait can reach.

pub mod trait_call_arms;
pub mod trait_conformance;
pub mod trait_edges;
pub mod trait_queries;
pub mod trait_slot;
