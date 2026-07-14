//! Blocking-IO offload — the libuv-style worker-thread side of the event loop.
//!
//! Regular files, DNS lookups and full HTTP round-trips have no readiness fd
//! `poll(2)` can subscribe to, so each operation runs on a dedicated worker
//! thread and registers an awaitable handle with the runtime. An error outcome
//! is raised on the **consuming** thread when the future is awaited —
//! `try { await op } catch` behaves exactly like the sync variants.

use crate::task_table::TaskEntry;
use crate::thread::{next_handle, tasks};

/// What a blocking offload produced. Errors carry the exception class +
/// message so the consuming thread can raise them — the offload thread's own
/// exception slot dies with its TLS.
pub struct OffloadOutcome {
    pub result: i64,
    pub error: Option<(String, String)>,
}

impl OffloadOutcome {
    /// Successful outcome carrying `result`.
    pub fn ok(result: i64) -> Self {
        Self {
            result,
            error: None,
        }
    }

    /// Failed outcome: the consuming `await` will raise `class` with `message`.
    pub fn err(class: &str, message: String) -> Self {
        Self {
            result: 0,
            error: Some((class.to_string(), message)),
        }
    }
}

/// Offload a blocking operation (file read, DNS lookup, HTTP round-trip) onto
/// its own thread and return an awaitable `Future<T>` handle. Unlike a user
/// `spawn` `Task<T>`, the result is consumed with `await`, and a worker error
/// is raised on the consuming thread.
pub fn register_offload(work: impl FnOnce() -> OffloadOutcome + Send + 'static) -> i64 {
    let id = next_handle();
    let jh = std::thread::spawn(work);
    tasks().lock().insert_plain(id, TaskEntry::Offload(jh));
    id
}
