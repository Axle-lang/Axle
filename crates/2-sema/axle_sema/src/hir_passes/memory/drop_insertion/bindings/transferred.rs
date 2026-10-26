//! The names in one body that hold storage the **caller** transferred to it.
//!
//! Read by `returns_fresh`: a transferred name handed back makes the caller the
//! sole owner again. Flow-insensitive, which loses a release and never invents
//! one.

use std::collections::HashSet;

use axle_hir::visitor::{self, HirVisit};
use axle_hir::{HirFunction, HirStmt, HirStmtKind, LocalId, ParamId};

use crate::hir_passes::memory::drop_insertion::ledger::release::Backed;
use crate::hir_passes::memory::drop_insertion::program::collectors::peel_to_backed;

/// The names in one body that hold storage the caller transferred to it.
///
/// Two sets rather than one predicate, because the second is derived from the
/// first: an `own` parameter, and a local whose declaration binds one
/// (`let c = n; … return c;`). Both are reached through the same peeler the
/// release ledger uses ([`peel_to_backed`]), so "which name is this" cannot mean
/// one thing here and another where the release is filed.
///
/// A name the body writes is excluded from both. A parameter slot (`n = other;`)
/// or a local slot may be made to hold something else entirely, and the
/// transfer proved nothing about *that*.
pub(in super::super) struct Transferred {
    /// Every `own` parameter the caller passed and the body
    /// never wrote through its own slot — the injected receiver excepted.
    pub(in super::super) params: HashSet<ParamId>,
    /// Every never-reassigned local declared from one of them.
    pub(in super::super) locals: HashSet<LocalId>,
}

impl Transferred {
    /// The transferred names of `f`, given the locals and parameters its body
    /// writes (`axle_hir::collect_binding_writes`).
    pub(in super::super) fn of(
        f: &HirFunction,
        written_locals: &HashSet<LocalId>,
        written_params: &HashSet<ParamId>,
    ) -> Self {
        let self_param = f.receiver_param();
        let params: HashSet<ParamId> = f
            .params
            .iter()
            // A receiver is injected rather than passed, and `own self` does
            // retain the argument; excluding it withholds rather than derives,
            // so a body returning its receiver stays unproven and the caller
            // takes no release the callee's own exit might also take.
            .filter(|p| Some(p.id) != self_param)
            .filter(|p| p.ownership.retains_argument())
            .filter(|p| !written_params.contains(&p.id))
            .map(|p| p.id)
            .collect();

        let mut binder = TransferredLocals {
            self_param,
            params: &params,
            written: written_locals,
            locals: HashSet::new(),
        };
        visitor::walk_hir_block(&mut binder, &f.body);
        let locals = binder.locals;
        Self { params, locals }
    }
}

/// The locals declared from a transferred parameter — `let c = n;`.
struct TransferredLocals<'a> {
    self_param: Option<ParamId>,
    params: &'a HashSet<ParamId>,
    written: &'a HashSet<LocalId>,
    locals: HashSet<LocalId>,
}

impl HirVisit for TransferredLocals<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(d) = &stmt.kind {
            if let Some(init) = &d.init {
                if let Some(Backed::Param(p)) = peel_to_backed(init, self.self_param) {
                    if self.params.contains(&p) && !self.written.contains(&d.local) {
                        self.locals.insert(d.local);
                    }
                }
            }
        }
        visitor::walk_hir_stmt(self, stmt);
    }
}
