//! Function-exit cleanup machinery.
//!
//! Two shapes of "exit chain" exist in the codegen and they have
//! historically been implemented inline at every site that needs
//! one:
//!
//! 1. **Clean exit** (return / tail expr) — used by
//!    [`super::super::exit::emit_function_exit`]. Order:
//!    `flush_pending_defers` → `emit_pending_cleanups` →
//!    `emit_arena_reset_if_used` → terminator. The `defers-first`
//!    ordering matches the source-level intuition that
//!    `defer free(p)` fires before any `synchronized` unlocks.
//!
//! 2. **Unwind exit** (throw / post-call propagation / rethrow) —
//!    used by `exceptions::throw_stmt`,
//!    `exceptions::unwind::emit_unwind_propagation`, and
//!    `exceptions::unwind::rethrow_exception`. Order today:
//!    `emit_pending_cleanups` → `flush_pending_defers` →
//!    `emit_arena_reset_if_used` → terminator. The `cleanups-first`
//!    ordering predates the clean-exit factorisation; consolidating
//!    on the same order is a follow-up flagged by the audit but
//!    deliberately out of scope here (would be a behavioural change).
//!
//! [`unwind_chain::run`] captures shape #2 in one helper so the
//! three unwind sites stop hand-rolling the sequence; the audit
//! warns that adding a fourth step (e.g. "release arena_refs
//! locaux") would otherwise have to land in three places.

pub(crate) mod dispatch;
pub(crate) mod unwind_chain;

pub(crate) use dispatch::emit_cleanup;
