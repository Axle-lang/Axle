//! Whether the mutual exclusion a `synchronized` block asks for can be
//! observed by anything.
//!
//! Carried by [`crate::HirSynchronizedStmt`]; written by `axle_sema`'s
//! `monitor_exclusion` analysis from the escape verdict of the allocation the
//! lock operand names, read by codegen's `synchronized` lowering to decide
//! whether the block emits its lock at all.

use serde::{Deserialize, Serialize};

/// What is proven about one `synchronized` block's mutual exclusion.
///
/// The monitor is keyed on the address the lock operand evaluates to, so the
/// exclusion it buys is observable only if something *other* than the running
/// frame can name that address. When the allocation it names cannot leave the
/// frame that made it, nothing can — and the two FFI calls the block would
/// otherwise wrap itself in are pure cost.
///
/// The default is the absence of a claim, because the mistake is asymmetric: a
/// block wrongly held `Vacuous` emits no lock, and a lock the program needed is
/// gone with no diagnostic anywhere. A block wrongly held `Observable` pays for
/// a monitor it did not need.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum MonitorExclusion {
    /// Another execution context can reach the guarded object: the block takes
    /// the monitor.
    #[default]
    Observable,
    /// The guarded object's address cannot leave the frame that allocated it,
    /// so no thread, task or coroutine can name it. The exclusion is vacuous
    /// and the block emits neither the lock nor its cleanup.
    Vacuous,
}
