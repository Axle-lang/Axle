//! Wide vector locals a moved loop reads, defined again inside the new function.
//!
//! A vector wider than 128 bits cannot cross the call between the two levels,
//! so a loop reading one from outside would stay. When the local's definition
//! can be recomputed there with the same value, the declaration is copied ahead
//! of the loop instead, and the loop reads its own copy.
//!
//! A definition is recomputable when it is an immutable `let` whose initialiser
//! is a pure vector constructor ([`HirExpr::is_recomputable`]) over bindings
//! that hold one value for the whole function: immutable locals with an
//! initialiser, and parameters the body never writes. Anything else (a call, a
//! load, a mutable operand) is left as the loop's refusal.
//!
//! Entry: one function and the scan of one of its loops. Exit: the declarations
//! to copy, original nodes untouched; the caller refreshes their ids.

use std::collections::{HashMap, HashSet};

use axle_common::{Mutability, OwnershipKind};
use axle_hir_core::ids::{LocalId, ParamId};

use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_stmt, HirVisit};

use crate::hir_passes::outlining::scan::Scan;

/// The definitions of one function's wide locals that a copy may recompute.
pub(super) struct Rematerialisation {
    definitions: HashMap<LocalId, HirStmt>,
}

impl Rematerialisation {
    /// The recomputable wide definitions of `f`.
    pub(super) fn of(program: &HirProgram, f: &HirFunction) -> Self {
        let writes = f.body.binding_writes();
        let mut census = Census {
            program,
            fixed: HashSet::new(),
            wide: HashMap::new(),
        };
        census.visit_block(&f.body);
        let fixed_params: HashSet<ParamId> = f
            .params
            .iter()
            .filter(|p| p.ownership != OwnershipKind::Mutable && !writes.params.contains(&p.id))
            .map(|p| p.id)
            .collect();
        let holds_one_value = |l: &LocalId| census.fixed.contains(l) && !writes.locals.contains(l);
        let definitions = census
            .wide
            .iter()
            .filter(|(_, stmt)| {
                stmt.as_variable_decl()
                    .and_then(|decl| decl.init.as_ref())
                    .map(|init| init.binding_reads())
                    .is_some_and(|reads| {
                        reads.locals.iter().all(holds_one_value)
                            && reads.params.iter().all(|p| fixed_params.contains(p))
                    })
            })
            .map(|(local, stmt)| (*local, stmt.clone()))
            .collect();
        Self { definitions }
    }

    /// The declarations to copy ahead of a loop whose run `scan` read: one per
    /// outer wide local it reads that has a recomputable definition, in local
    /// order.
    pub(super) fn copies_for(&self, scan: &Scan) -> Vec<HirStmt> {
        scan.read_locals
            .iter()
            .filter(|l| !scan.declared.contains(l))
            .filter_map(|l| self.definitions.get(l))
            .cloned()
            .collect()
    }
}

/// Every immutable declaration with an initialiser, and among them the wide
/// vector ones whose initialiser has a recomputable shape.
struct Census<'p> {
    program: &'p HirProgram,
    fixed: HashSet<LocalId>,
    wide: HashMap<LocalId, HirStmt>,
}

impl HirVisit for Census<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            if let (Mutability::Immutable, Some(init)) = (&decl.mutability, &decl.init) {
                self.fixed.insert(decl.local);
                let recomputable = self.program.passes_wide_vector(&decl.ty)
                    && init.is_vector_constructor()
                    && init.is_recomputable();
                if recomputable {
                    self.wide.insert(decl.local, stmt.clone());
                }
            }
        }
        walk_hir_stmt(self, stmt);
    }
}
