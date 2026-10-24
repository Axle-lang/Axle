//! The `axle_reactor_*` entries the runtime's `io_poller` reaches across the
//! reactor archive's C boundary, and the verdict codes `arm` answers with.
//!
//! The reactor is a separate staticlib so the runtime names none of its
//! dependencies; the cost is that the two halves agree only by spelling. The
//! reactor's own test pins its exported names to these constants and the
//! runtime's pins its `extern` block to them.

/// `axle_reactor_arm(key, socket, writable) -> i32`.
pub const ARM: &str = "axle_reactor_arm";
/// `axle_reactor_rearm(key, socket, writable) -> i32`.
pub const REARM: &str = "axle_reactor_rearm";
/// `axle_reactor_disarm(socket)`.
pub const DISARM: &str = "axle_reactor_disarm";
/// `axle_reactor_disarm_key(key, socket)`.
pub const DISARM_KEY: &str = "axle_reactor_disarm_key";
/// `axle_reactor_forget_dropped(socket, out, cap) -> i64`.
pub const FORGET_DROPPED: &str = "axle_reactor_forget_dropped";
/// `axle_reactor_is_armed(key) -> i32`.
pub const IS_ARMED: &str = "axle_reactor_is_armed";
/// `axle_reactor_has_armed() -> i32`.
pub const HAS_ARMED: &str = "axle_reactor_has_armed";
/// `axle_reactor_wait(timeout_nanos, out, cap) -> i64`.
pub const WAIT: &str = "axle_reactor_wait";
/// `axle_reactor_teardown()`.
pub const TEARDOWN: &str = "axle_reactor_teardown";
/// `axle_reactor_notifier() -> handle`.
pub const NOTIFIER: &str = "axle_reactor_notifier";
/// `axle_reactor_notify(handle)`.
pub const NOTIFY: &str = "axle_reactor_notify";
/// `axle_reactor_notifier_release(handle)`.
pub const NOTIFIER_RELEASE: &str = "axle_reactor_notifier_release";

/// Every reactor entry.
pub const ALL: [&str; 12] = [
    ARM,
    REARM,
    DISARM,
    DISARM_KEY,
    FORGET_DROPPED,
    IS_ARMED,
    HAS_ARMED,
    WAIT,
    TEARDOWN,
    NOTIFIER,
    NOTIFY,
    NOTIFIER_RELEASE,
];

/// `arm` / `rearm` verdict: the queue holds a registration.
pub const WATCHING: i32 = 1;

/// `arm` / `rearm` verdict: nothing watches the handle.
pub const UNWATCHED: i32 = 0;
