//! Exception-related statement lowering — `throw` and `try/catch`.
//!
//! **Direct** throws inside a `try { … }` body are caught by
//! compile-time class-id comparison — no LLVM `invoke` /
//! `landingpad`, no RTTI, no stack unwinding. Throws that escape
//! via a function call are stashed in a thread-local by
//! `__axle_throw(ptr, class_id)` (which now returns normally) and
//! picked up by codegen-emitted `axle_has_exception()` polling
//! around every user call.
//!
//! LLVM-native EH (`invoke` / `landingpad`) is blocked by inkwell's
//! lack of MSVC SEH funclet primitives (`build_catch_pad` /
//! `build_catch_switch`) — the polling model is the cross-platform
//! workaround tracked in `.claude/roadmap/remaining.md`
//! "Priority 1 — Real TryCatch".
//!
//! Lowering shape:
//!
//! - **throw** outside a try-scope → `__axle_throw(ptr, class_id)`,
//!   then `axle_unhandled_exception()` + `unreachable`.
//! - **throw** inside a try-scope → store the exception pointer
//!   and its static class id into the scope's allocas, branch to
//!   the scope's dispatch BB. Compile-time only.
//! - **try { B } catch e1 : T1 { H1 } catch e2 : T2 { H2 }** is
//!   orchestrated by [`try_catch::lower_try_catch`] — see the body
//!   of that function for the per-phase blow-by-blow.
//! - **finally { F }** runs on every exit path. The two
//!   normal-completion edges (try fall-through and each catch
//!   fall-through) route through one shared `finally` block that runs
//!   `F` then branches to the merge point; the rethrow tail and every
//!   abrupt exit (`return` / `break` / `continue` / a `throw`
//!   escaping a catch body) emit `F` inline via
//!   `ProgramCodegen::emit_finallies_above_depth`. A `finally` that
//!   itself exits abruptly (its own `return` / `throw`) supersedes the
//!   in-flight transfer — the block is then terminated and the
//!   original exception / return is dropped.
//!
//! ## Module map
//!
//! - [`throw`] — `lower_throw` + the runtime-stash helper.
//! - [`try_catch`] — orchestrator for `try / catch` lowering.
//! - [`try_layout`] — `TryCatchLayout` allocas + BB allocation.
//! - [`dispatch`] — body / dispatch-chain / handler emission.
//! - [`unwind`] — `emit_unwind_terminator` + propagation +
//!   rethrow.
//! - [`post_call_check`] — `axle_has_exception` polling after
//!   user-function calls.

pub(super) mod dispatch;
pub(super) mod post_call_check;
pub(super) mod throw;
pub(super) mod try_catch;
pub(super) mod try_layout;
pub(super) mod unwind;

// Public surface used by `expr::lower` / `stmt::lower` / `calls::lower_call`.
pub(in crate::hir_codegen) use post_call_check::emit_post_call_unwind_check;
pub(in crate::hir_codegen) use throw::lower_throw;
pub(in crate::hir_codegen) use try_catch::lower_try_catch;
// `unwind::emit_unwind_terminator` is `pub(in crate::hir_codegen)` directly
// from its defining module; no need to re-export it here.

use axle_hir::{HirProgram, TypeId};

/// `expected` plus every class id whose `base` chain reaches it —
/// the set a `catch e : Expected` clause must match against so
/// `catch e : Exception` covers every subclass. Reads the closure
/// stamped by sema's `analysis::subclass_closure`. Returns `[expected]`
/// alone when the closure has no entry (unregistered TypeId, e.g.
/// stdlib root type in a test harness).
pub(super) fn catch_id_set(program: &HirProgram, expected: TypeId) -> Vec<u32> {
    match program.subclass_closure.get(&expected) {
        Some(ids) => ids.iter().map(|t| t.0).collect(),
        None => vec![expected.0],
    }
}
