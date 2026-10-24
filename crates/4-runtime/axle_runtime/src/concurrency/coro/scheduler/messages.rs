//! The wording of the three `IllegalStateException`s the IO event loop raises
//! on a future's behalf, in one place so each reason reads the same wherever it
//! is raised.
//!
//! Each message names the construct (`async IO`) and then the reason, the shape
//! the concurrency refusal table gives every other raise.

/// The raise a pending IO future carries when the event queue dropped its
/// descriptor's registration: the operation was abandoned, and no later
/// readiness event can report it ready. Every key that loses its registration
/// carries one of its own.
pub(super) const ORPHANED_REGISTRATION_MESSAGE: &str =
    "async IO: the event queue dropped this socket's registration";

/// The raise an IO future carries when the event queue refused to watch its
/// socket at registration, so nothing could ever report it ready.
pub(crate) const UNWATCHABLE_SOCKET_MESSAGE: &str =
    "async IO: the event queue would not watch this socket";

/// The raise an IO future carries when its completion attempt panicked: the
/// panic is caught before it reaches the `extern "C"` await boundary, and the
/// awaiter receives this instead.
pub(super) const COMPLETION_PANICKED_MESSAGE: &str =
    "async IO: an operation panicked while completing";
