//! How each launch keeps its arguments alive — the per-argument
//! [`axle_hir::expr::ArgHandover`] every `Spawn` node carries.
//!
//! A task outlives the statement that launched it, and may outlive the frame.
//! The rule stated here for each argument: the task owns or co-owns it for its
//! whole run. A `Shared<T>` is co-owned; an owned value the frame never names
//! again is handed over, unless the task may hand back a value that names it
//! (a target returning a field of its argument); an argument reading a field of
//! such an object hands the object over whole; a stdlib handle is left open;
//! everything else stays with the frame.
//!
//! Part of the escape pass because it answers the same question one level
//! down — what outlives the scope that made it — and because its readers come
//! after it: `drop_insertion` withholds the frame's release of what the task
//! takes, `launch_check` refuses a lent argument whose handle leaves the frame
//! or dies with it unread (E0769), codegen raises and releases.
//!
//! Entry: every body as lowered, before `drop_insertion`. Exit: every launch in
//! every function body carries one handover per argument. A lambda that is not
//! machine is a function body by then, and a capturing lambda is refused before
//! any launch in it is read.
//!
//! What no handover gives the task stays with the frame, and one case of that is
//! the frame's to release: an object or a stdlib handle every task launched on
//! which the frame awaits on every normal path ([`joined_tasks`]).
//!
//! [`entry`] gathers the tables, [`fate`] answers per argument, [`last_use`]
//! per statement, [`stamp`] writes, and [`joined_tasks`] refines the allocation
//! verdict from what the handovers left lent.

mod appearances;
mod block_scope;
mod entry;
mod fate;
mod joined_tasks;
mod last_use;
mod stamp;
#[cfg(test)]
mod tests;

pub(super) use entry::stamp_handovers;
