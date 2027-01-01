//! What a call hands the binding it initialises: fresh owned storage, a
//! heap-env closure, or nothing the walker may release.
//!
//! Role: the questions the declaration walk asks of an initialiser before it
//! registers a cleanup. Each answers `false` or `None` for a callee it cannot
//! prove, which registers nothing: a leak at worst, never a double free.

use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirExpr, StorageOrigin};
use axle_hir::stmt::HirVariableDecl;

use super::walker::Walker;
use crate::hir_passes::memory::drop_insertion::decision::journal::{
    note_environment_release, ReleaseSite,
};
use crate::hir_passes::memory::drop_insertion::program::callee_returns::CalleeReturns;
use crate::hir_passes::memory::drop_insertion::program::closure_env::ClosureEnvDrop;

impl Walker<'_> {
    /// What the callees of the program hand their callers, over the tables this
    /// walk holds.
    pub(in super::super) fn callee_returns(&self) -> CalleeReturns<'_> {
        CalleeReturns {
            facts: self.tables.exit_retention.facts,
            proven: self.tables.returns_owned_fresh,
            dispatch: self.tables.trait_dispatch,
        }
    }

    /// `true` when `init` is the result of a call to a function that provably
    /// returns a fresh heap-env closure (`returns_owned_closure`). Gates the
    /// `DropClosureEnv` registration of a call result — the mirror of
    /// [`CalleeReturns::hands_over_value`] for closure environments.
    pub(in super::super) fn call_returns_owned_closure(&self, init: Option<&HirExpr>) -> bool {
        self.closure_env_drop_of(init).is_some()
    }

    /// The teardown the scope of `decl` owes for the closure environment it
    /// binds, `None` when it owns none.
    pub(super) fn closure_env_held_by(&self, decl: &HirVariableDecl) -> Option<ClosureEnvDrop> {
        if !matches!(decl.ty, HirType::Function(_)) {
            return None;
        }
        let teardown = self
            .closure_env_drop_of(decl.init.as_ref())
            .or_else(|| self.sole_closure_names.get(&decl.local).cloned());
        if let Some(init) = &decl.init {
            note_environment_release(ReleaseSite::Initialiser(init.id), teardown.is_some());
        }
        teardown
    }

    /// The env-teardown layout of the heap-env closure `init`'s callee
    /// returns, or `None` when `init` is not such a call.
    ///
    /// Resolves the callee through `facts` and reads its stamped
    /// `returns_owned_closure` entry so the caller's `DropClosureEnv` releases
    /// the exact co-owned `Shared<T>` fields.
    pub(super) fn closure_env_drop_of(&self, init: Option<&HirExpr>) -> Option<ClosureEnvDrop> {
        let StorageOrigin::Call(call) = init?.storage_origin() else {
            return None;
        };
        let fid = self.tables.exit_retention.facts.resolve(&call.target)?;
        self.tables
            .returns_owned_closure
            .get(fid.index())?
            .owed()
            .cloned()
    }
}
