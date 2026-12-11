//! What a call hands the binding it initialises: fresh owned storage, a
//! heap-env closure, or nothing the walker may release.
//!
//! Role: the questions the declaration walk asks of an initialiser before it
//! registers a cleanup. Each answers `false` or `None` for a callee it cannot
//! prove, which registers nothing: a leak at worst, never a double free.

use axle_hir::expr::{HirExpr, HirExprKind};

use super::walker::Walker;
use crate::hir_passes::memory::drop_insertion::program::callee_returns::CalleeReturns;
use crate::hir_passes::memory::drop_insertion::program::closure_env::ClosureEnvDrop;

impl Walker<'_> {
    /// `true` when `init` is a `Call` to a function that provably returns
    /// a freshly-allocated owned object (`returns_owned_fresh`).
    ///
    /// Gates the `Call`-init `DropOwnedObject` registration: a callee returning
    /// an alias (`return this` builder chaining, a returned parameter) is
    /// `false`, so its binding is never registered — registering it would
    /// double-free the shared backing (or `libc::free` a stack-promoted
    /// receiver).
    pub(in super::super) fn call_returns_fresh_owned(&self, init: Option<&HirExpr>) -> bool {
        let Some(init) = init else {
            return false;
        };
        let HirExprKind::Call(call) = &init.kind else {
            return false;
        };
        self.callee_returns().hands_over(&call.target)
    }

    /// What the callees of the program hand their callers, over the tables this
    /// walk holds.
    pub(in super::super) fn callee_returns(&self) -> CalleeReturns<'_> {
        CalleeReturns {
            facts: self.tables.exit_retention.facts,
            proven: self.tables.returns_owned_fresh,
            dispatch: self.tables.trait_dispatch,
        }
    }

    /// `true` when `init` is a `Call` to a function that provably returns a
    /// fresh heap-env closure (`returns_owned_closure`). Gates the
    /// `Call`-init `DropClosureEnv` registration — the mirror of
    /// [`Self::call_returns_fresh_owned`] for closure environments.
    pub(in super::super) fn call_returns_owned_closure(&self, init: Option<&HirExpr>) -> bool {
        self.closure_env_drop_of(init).is_some()
    }

    /// The env-teardown layout of the heap-env closure `init`'s callee
    /// returns, or `None` when `init` is not such a call.
    ///
    /// Resolves the callee through `facts` and reads its stamped
    /// `returns_owned_closure` entry so the caller's `DropClosureEnv` releases
    /// the exact co-owned `Shared<T>` fields.
    pub(super) fn closure_env_drop_of(&self, init: Option<&HirExpr>) -> Option<ClosureEnvDrop> {
        let HirExprKind::Call(call) = &init?.kind else {
            return None;
        };
        let fid = self.tables.exit_retention.facts.resolve(&call.target)?;
        self.tables.returns_owned_closure.get(fid as usize)?.clone()
    }
}
