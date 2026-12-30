//! What a body does to memory: the effects that can change a value read from
//! it, the byte a fill replicates, the field a getter hands back, the store
//! checks a bounded slot still carries, and which expressions answer the same
//! value when evaluated again; and what a holder owes the values it owns.

pub mod array_fill;
pub mod borrowed_return;
pub mod memory_effects;
pub mod owned_releases;
pub mod recomputable;
pub mod window_checks;
