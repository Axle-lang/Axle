//! The runtime's IO entries a stdlib socket reaches by C symbol.
//!
//! A reactor registration belongs to the carrier that armed it, while a socket
//! can be dropped or closed from any thread — so the stdlib hands the
//! descriptor to the runtime's `io_poller`, which settles each registration on
//! its owning thread.
//!
//! No compiled program names these; they live here so the stdlib's `extern`
//! block and the runtime's `#[no_mangle]` definitions share one spelling.

/// `axle_io_release_socket(socket: i64)` — drop this thread's registration on
/// `socket` before the descriptor closes. Idempotent; a thread that armed
/// nothing on it returns without a syscall.
pub const RELEASE_SOCKET: &str = "axle_io_release_socket";

/// `axle_io_abandon_socket(socket: i64)` — `socket` was closed while IO futures
/// may still be parked on it. Every carrier that armed a key on it drops its
/// registration and attempts those futures again on its next wait, so each
/// settles on finding the socket closed instead of waiting for a readiness a
/// closed socket may never report.
pub const ABANDON_SOCKET: &str = "axle_io_abandon_socket";
