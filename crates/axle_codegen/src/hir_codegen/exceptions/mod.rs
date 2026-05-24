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
//! - **try { B } catch (T1 e1) { H1 } catch (T2 e2) { H2 }** is
//!   orchestrated by [`try_catch::lower_try_catch`] — see the body
//!   of that function for the per-phase blow-by-blow.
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

use axle_hir::{HirProgram, HirType, HirTypeDef, TypeId};

/// Extract the user `TypeId.0` from a thrown value's HIR type.
/// Returns `None` for non-class throws (the abort path doesn't
/// need a class id, and the dispatch chain treats `u32::MAX` as
/// "doesn't match any catch").
pub(super) fn static_class_id(ty: &HirType) -> Option<u32> {
    match ty {
        HirType::User(id) => Some(id.0),
        HirType::HeapOwned(inner)
        | HirType::HeapShared(inner)
        | HirType::Borrow(inner)
        | HirType::ArenaRef(inner, _)
        | HirType::Nullable(inner) => static_class_id(inner),
        _ => None,
    }
}

/// Collect `expected` plus every class id whose `base` chain reaches
/// it — the set a `catch (Expected e)` clause must match against so
/// `catch (Exception e)` covers every subclass. Iteration order
/// follows `program.types` (declaration order) for a stable IR.
pub(super) fn catch_id_set(program: &HirProgram, expected: TypeId) -> Vec<u32> {
    std::iter::once(expected.0)
        .chain(program.types.iter().filter_map(|(id, def)| {
            matches!(def, HirTypeDef::Class { .. })
                .then_some(*id)
                .filter(|id| *id != expected && program.class_extends(*id, expected))
                .map(|id| id.0)
        }))
        .collect()
}
