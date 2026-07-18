//! Function-exit cleanup machinery.
//!
//! Two shapes of "exit chain" exist in the codegen, both routed
//! through this module so the ordering invariant is enforced at one
//! site:
//!
//! 1. **Clean exit** (return / tail expr) — used by
//!    [`crate::hir_codegen::exit::emit_function_exit`].
//! 2. **Unwind exit** (throw / post-call propagation / rethrow) —
//!    used by `exceptions::lower_throw`,
//!    `exceptions::unwind::emit_unwind_propagation`, and
//!    `exceptions::unwind::rethrow_exception` — captured in
//!    [`unwind_chain::run`].
//!
//! Both shapes share the same ordering:
//!
//! ```text
//! flush_pending_defers            // LIFO over defer_stack
//!   → emit_pending_cleanups       // synchronized unlocks, …
//!   → emit_owned_ffi_string_frees // libc buffers behind AxleStrings
//!   → emit_arena_rewind_if_used
//!   → terminator                  // ret / resume
//! ```
//!
//! Defers-first matches the source-level intuition that
//! `defer free(p)` fires before any `synchronized` unlock — and a
//! `try { sync(m) { defer X; throw } } catch e : X { … }` sees
//! the same sequence on both the throw and the early-return paths
//! through the same body.
//!
//! [`unwind_chain::run`] exists so the three unwind sites stop
//! hand-rolling the sequence; adding a fourth step (e.g. "release
//! arena_refs locaux") lands in exactly one place.

pub(crate) mod dispatch;
pub(crate) mod unwind_chain;

pub(in crate::hir_codegen) use dispatch::emit_cleanup;
