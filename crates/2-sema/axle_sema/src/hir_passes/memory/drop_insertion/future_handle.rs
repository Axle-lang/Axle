//! Which `Future<T>` locals a frame abandons — the `axle_coro_cancel` release
//! drop-insertion stamps for them.
//!
//! A task nobody joins outlives every name to it: the handle dies with its
//! frame and the result the task settles is filed for an awaiter that never
//! comes. Sema stamps a cancel on exactly those handles, so codegen transcodes
//! the release instead of the runtime guessing which owner is gone (CONV-001).
//!
//! The fact is the walk E0769 already runs ([`handles_unread_at_exit`]), read
//! under the **must** polarity ([`Unread::EveryPath`]) rather than the refusal's
//! some-path one. Here it selects the release rather than the refusal: a cancel
//! is emitted once at a scope exit every reaching path shares, so it may name
//! only a handle **no** path reads — a handle one path hands on is that path's
//! owner's, and cancelling it would release a row the owner still holds. A
//! launch-minted handle no path reads owns a result to release, and a borrowed
//! local behind it is E0769's to refuse.
//!
//! Entry: one user function, read-only. Exit: the scalar `Future<T>` locals a
//! launch minted and every exit leaves unread.

use std::collections::HashSet;

use axle_hir::{HirExpr, HirExprKind, HirFunction, LocalId};

use crate::hir_analyses::shared::handle_flow::{self, Unread};

/// The scalar `Future<T>` locals of `f` a launch minted and every exit of the
/// function leaves unread.
///
/// Only a **launch** mints a handle this scope may release: a `spawn` or a
/// direct `async fn` call owns a fresh row nothing else names. A handle reached
/// through a field, a call result or a parameter name is a copy whose owner is
/// elsewhere, so it is left alone — the direction that leaks, never the one
/// that cancels a handle another owner still awaits.
pub(super) fn abandoned_future_handles(f: &HirFunction) -> HashSet<LocalId> {
    let marks_launch =
        |e: &HirExpr| matches!(e.kind, HirExprKind::Spawn(_) | HirExprKind::CoroCreate(_));
    handle_flow::handles_unread_at_exit(f, &marks_launch, Unread::EveryPath)
        .into_iter()
        .filter(|id| {
            f.locals
                .iter()
                .any(|l| l.id == *id && l.ty.is_future_handle())
        })
        .collect()
}
