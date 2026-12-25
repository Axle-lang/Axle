//! Questions about traits: which traits a class reaches, the edges it writes,
//! which body it runs for a slot, which classes a call through a trait can
//! reach, and the traits a value type answers.

pub mod trait_call_arms;
pub mod trait_conformance;
pub mod trait_edges;
pub mod trait_queries;
pub mod trait_slot;
pub mod value_type_traits;
