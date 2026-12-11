//! What a body does to memory: the effects that can change a value read from
//! it, the byte a fill replicates, the field a getter hands back, and the
//! store checks a bounded slot still carries.

pub mod array_fill;
pub mod borrowed_return;
pub mod memory_effects;
pub mod window_checks;
