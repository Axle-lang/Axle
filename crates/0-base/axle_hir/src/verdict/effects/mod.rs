//! What running a function may do to memory its caller can see.

mod summary;
mod writes;

pub use summary::{MemoryEffect, PurityInfo, TerminationInfo};
pub use writes::{CalleeWrites, FieldSlot};
