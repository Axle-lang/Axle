//! Which bindings of one function the body may write — the facts behind the
//! `mutable` modifier.
//!
//! Entry: one [`HirFunction`]. Exit: the locals its `var` declarations bind and
//! the parameters declared `mut`, each asked by id. A local is looked up through
//! the declaration that binds it, never by position, because `HirFunction::locals`
//! has holes. Both facts are read off what sema stamped (`HirVariableDecl`'s
//! mutability, `HirParameter`'s ownership); nothing here reads the source spelling.

use std::collections::HashSet;

use axle_common::{Mutability, OwnershipKind};
use axle_hir_core::ids::{LocalId, ParamId};

use axle_hir::program::HirFunction;
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_function, walk_hir_stmt, HirVisit};

use super::legend::Mod;

/// The writable bindings of the function being coloured.
#[derive(Default)]
pub(super) struct Bindings {
    mutable_locals: HashSet<LocalId>,
    mutable_params: Vec<ParamId>,
}

impl Bindings {
    /// The writable bindings `function` declares.
    pub(super) fn of_function(function: &HirFunction) -> Self {
        let mut declared = VarDeclarations {
            locals: HashSet::new(),
        };
        walk_hir_function(&mut declared, function);
        let mutable_params = function
            .params
            .iter()
            .filter(|p| p.ownership == OwnershipKind::Mutable)
            .map(|p| p.id)
            .collect();
        Self {
            mutable_locals: declared.locals,
            mutable_params,
        }
    }

    /// The modifier bits for a local: `mutable` when a `var` declared it.
    pub(super) fn local_modifiers(&self, id: LocalId) -> u32 {
        match self.mutable_locals.contains(&id) {
            true => Mod::Mutable.bit(),
            false => 0,
        }
    }

    /// The modifier bits for a parameter: `mutable` when declared `mut`.
    pub(super) fn param_modifiers(&self, id: ParamId) -> u32 {
        match self.mutable_params.contains(&id) {
            true => Mod::Mutable.bit(),
            false => 0,
        }
    }
}

/// Collects the locals bound by a `var` declaration, at any depth.
struct VarDeclarations {
    locals: HashSet<LocalId>,
}

impl HirVisit for VarDeclarations {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            let is_var = decl.mutability == Mutability::Mutable;
            if is_var {
                self.locals.insert(decl.local);
            }
        }
        walk_hir_stmt(self, stmt);
    }
}
