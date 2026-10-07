//! Function-exit cleanup machinery.
//!
//! Two shapes of "exit chain" exist in the codegen, and both run the one
//! ordered list in [`steps`] — so the ordering invariant is a property of the
//! list rather than of two call sites agreeing:
//!
//! 1. **Clean exit** (return / tail expr) — the
//!    [`crate::hir_codegen::ProgramCodegen::emit_function_exit`] chain, which
//!    runs [`steps::emit`] between the `finally` sweep and its terminator.
//! 2. **Unwind exit** (throw / post-call propagation / rethrow) —
//!    used by `exceptions::lower_throw`,
//!    `exceptions::unwind::emit_unwind_propagation`, and
//!    `exceptions::unwind::rethrow_exception` — which runs the same
//!    [`steps::emit`].
//!
//! The order, once:
//!
//! ```text
//! emit_pending_cleanups           // synchronized unlocks, …
//!   → emit_owned_ffi_string_frees // libc buffers behind AxleStrings
//!   → emit_caught_exception_frees // objects of the handlers being left
//!   → emit_arena_rewind_if_used
//!   → terminator                  // ret / resume
//! ```
//!
//! The caught-exception step is bounded by a floor on each shape, because who
//! the exception abandons depends on where it goes. On the clean exits and on
//! the throw that leaves the frame the floor is `0` — every live handler is
//! left. On a throw routed to an enclosing `try` the floor is that scope's
//! [`TryScope::caught_exception_depth`](super::TryScope), so a `try` nested
//! inside a catch handler does not release the enclosing handler's object. A
//! rethrow re-stashes the pointer instead of releasing it, and sema guarantees
//! it never has an owner here: `throw e` makes the binding escape, so
//! `binding_owned` is `false` and no `CaughtExceptionOwner` was ever pushed.
//!
//! A source `defer` runs ahead of all of it, and not from here: its
//! body is already in the HIR at this exit, put there by
//! `hir_passes::drop_insertion` so it interleaves LIFO with the
//! scope's own releases. A chain step could only fire it after the
//! whole body, which is the one position that is wrong.
//!
//! [`steps::emit`] exists so no site hand-rolls the sequence, and
//! [`steps::is_empty`] so no caller predicts it: both fold the same list of
//! steps, so the predicate cannot come to disagree with the emission.

pub(crate) mod dispatch;
pub(crate) mod steps;

pub(in crate::hir_codegen) use dispatch::emit_cleanup;
