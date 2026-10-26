//! Registration of a future that is already complete.
//!
//! Entry: a result the caller computed inline. Exit: a handle whose `Done` row
//! is filed, awaiting its consumer.

use crate::handle_bind::{mint_handle, HandleOwner};
use crate::thread::file_into_tasks;

use super::capture::settle_value;

/// Register a future that is **already complete** — the caller resolved it
/// inline (e.g. a write the kernel accepted in full) with no `IoPollable`
/// left to poll. A pending raise is captured into the entry, as in
/// [`crate::coro::register_io_eager`]. Re-exported from `coro` so the
/// stdlib reaches it on the `coro::` path with the other `register_*`.
pub fn register_ready(result: i64) -> i64 {
    let id = mint_handle(HandleOwner::current());
    let entry = settle_value(result);
    file_into_tasks(|t| t.insert_settled(id, entry));
    id
}
