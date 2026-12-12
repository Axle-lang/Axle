//! What running a function may do to memory its caller can see.

mod call_site;
mod error_mask;
mod summary;
mod writes;

pub use call_site::{BufferElementCount, CallReturn, CallerBuffers, TailPosition};
pub use error_mask::{ErrorMask, ErrorRanks};
pub use summary::{MemoryEffect, PurityInfo, TerminationInfo};
pub use writes::{CalleeWrites, FieldSlot};
