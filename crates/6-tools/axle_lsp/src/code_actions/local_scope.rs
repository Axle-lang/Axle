//! The locals of a function a name can resolve to at a byte offset, as the
//! lookup the code actions and the receiver resolution ask.
//!
//! The scope rules themselves (a `let` of a closed block, a loop or catch
//! binder, a match-arm pattern) are `axle_sema_facts`'s
//! [`ScopePoint::visible_locals`]; this module only keeps the answer as a
//! set that a `HirLocal` is tested against.
//!
//! Entry: a function, the document's source id and an offset in the live rope.
//! Exit: a yes / no per local.

use std::collections::HashSet;

use axle_diagnostics::SourceId;
use axle_hir_core::ids::LocalId;

use axle_hir::program::{HirFunction, HirLocal};

use axle_sema_facts::scope::ScopePoint;

/// The locals of one function that a name written at `offset` can resolve to.
pub(crate) struct LocalScope {
    visible: HashSet<LocalId>,
}

impl LocalScope {
    /// The locals of `function` visible at `offset` of `source`.
    pub(crate) fn at(function: &HirFunction, source: SourceId, offset: u32) -> Self {
        Self {
            visible: ScopePoint { source, offset }
                .visible_locals(function)
                .into_iter()
                .collect(),
        }
    }

    /// Whether `local` is declared in the source, before the offset, and not in
    /// a scope that closed before it.
    pub(crate) fn admits(&self, local: &HirLocal) -> bool {
        self.visible.contains(&local.id)
    }
}
