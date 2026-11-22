//! The hooks the compiler emits into a profiling build, and what they arm
//! beyond the profiler's own tree.
//!
//! Entry: [`__axle_prof_enter`] and [`__axle_prof_exit`] around every function,
//! [`__axle_prof_catch`] where a handler takes control. Exit: the profiler's
//! tree is updated, and from the first entry on, the `Shared<T>` block cache
//! reports its blocks to the address tracker, which charges each one to the
//! call path that asked for it.
//!
//! A door of its own, above the profiler and the tracker both: the tracker
//! charges call paths the profiler owns, so the profiler cannot also name the
//! tracker to arm it. Only generated code of a profiling build calls these
//! hooks, so an unprofiled link reaches no tracker through them.

use crate::alloc_track::record_shared_block;
use crate::profile;
use crate::shared_block_trace::SHARED_BLOCKS;

/// Enter `fn_id`. Returns the stack depth to unwind to on the way out
/// ([`profile::enter`]).
///
/// The cache's blocks are charged from the first entry on. After that call the
/// install only loads the slot.
#[no_mangle]
pub extern "C" fn __axle_prof_enter(fn_id: i64) -> i64 {
    SHARED_BLOCKS.install(record_shared_block);
    profile::enter(fn_id)
}

/// Leave a function, unwinding the shadow stack to `depth`
/// ([`profile::exit`]).
#[no_mangle]
pub extern "C" fn __axle_prof_exit(depth: i64) {
    profile::exit(depth);
}

/// A `catch` took control back in the function that entered at `depth`
/// ([`profile::catch`]).
#[no_mangle]
pub extern "C" fn __axle_prof_catch(depth: i64) {
    profile::catch(depth);
}
