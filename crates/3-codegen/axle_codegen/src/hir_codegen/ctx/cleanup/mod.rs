//! Function-exit cleanup machinery.
//!
//! Two shapes of "exit chain" exist in the codegen, both sharing the
//! cleanup step routed through this module so the ordering invariant
//! is enforced at one site:
//!
//! 1. **Clean exit** (return / tail expr) — the
//!    [`crate::hir_codegen::ProgramCodegen::emit_function_exit`] chain.
//! 2. **Unwind exit** (throw / post-call propagation / rethrow) —
//!    used by `exceptions::lower_throw`,
//!    `exceptions::unwind::emit_unwind_propagation`, and
//!    `exceptions::unwind::rethrow_exception` — captured in
//!    [`unwind_chain::run`].
//!
//! Both shapes share the same ordering:
//!
//! ```text
//! emit_pending_cleanups           // synchronized unlocks, …
//!   → emit_owned_ffi_string_frees // libc buffers behind AxleStrings
//!   → emit_arena_rewind_if_used
//!   → terminator                  // ret / resume
//! ```
//!
//! A source `defer` runs ahead of all of it, and not from here: its
//! body is already in the HIR at this exit, put there by
//! `hir_passes::drop_insertion` so it interleaves LIFO with the
//! scope's own releases. A chain step could only fire it after the
//! whole body, which is the one position that is wrong.
//!
//! [`unwind_chain::run`] exists so the three unwind sites stop
//! hand-rolling the sequence; adding a fourth step (e.g. "release
//! arena_refs locaux") lands in exactly one place.

pub(crate) mod dispatch;
pub(crate) mod unwind_chain;

pub(in crate::hir_codegen) use dispatch::emit_cleanup;
