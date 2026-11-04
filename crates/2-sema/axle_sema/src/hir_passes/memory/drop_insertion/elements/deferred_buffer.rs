//! The bindings whose buffer arrives by a store instead of a declaration.
//!
//! `let mut all : ProcInfo[];` followed by `all = list();` is how a value that
//! can only be produced under a `try` is written. The declaration says nothing
//! about ownership; the store does, and the element proof has to read it there —
//! otherwise every such binding keeps the slots of the buffer it was given and
//! leaks them.
//!
//! Entry: one function body and the caller's "this store acquires a buffer"
//! predicate. Exit: the bindings declared `null` that at least one store fills,
//! every one of whose stores the predicate accepts.
//!
//! Which way it errs: a binding with a single store the predicate refuses is
//! left out, which withholds the per-slot walk — a leak, never a second
//! release.

use std::collections::{HashMap, HashSet};

use axle_hir::visitor::{walk_hir_expr, walk_hir_function, walk_hir_stmt, HirVisit};
use axle_hir::{HirExpr, HirExprKind, HirFunction, HirLValue, HirStmt, HirStmtKind, LocalId};

use axle_hir_facts::place::alias::peel_transparent;

/// The bindings of `f` declared `null` whose every store hands this scope a
/// buffer it owns. `acquires` answers one store's value.
pub(super) fn deferred_acquired(
    f: &HirFunction,
    acquires: &dyn Fn(&HirExpr) -> bool,
) -> HashSet<LocalId> {
    let mut scan = Stores {
        acquires,
        null_declared: HashSet::new(),
        stores: HashMap::new(),
    };
    walk_hir_function(&mut scan, f);
    scan.null_declared
        .into_iter()
        .filter(|local| {
            scan.stores
                .get(local)
                .is_some_and(|tally| tally.count > 0 && tally.all_acquire)
        })
        .collect()
}

/// The stores into one binding.
struct StoreTally {
    /// How many stores target the binding.
    count: u32,
    /// Whether every one of them acquires the buffer.
    all_acquire: bool,
}

/// The bindings declared `null`, and the tally of the stores into each.
struct Stores<'a> {
    acquires: &'a dyn Fn(&HirExpr) -> bool,
    null_declared: HashSet<LocalId>,
    stores: HashMap<LocalId, StoreTally>,
}

impl HirVisit for Stores<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            // A value-less owning buffer: `let mut all : ProcInfo[];` — the
            // rewrite gives it a `null` initialiser, but the analysis runs on
            // the source shape, where there is none.
            let unset = decl
                .init
                .as_ref()
                .is_none_or(|init| matches!(peel_transparent(init).kind, HirExprKind::NullLiteral));
            if unset {
                self.null_declared.insert(decl.local);
            }
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Assign(assign) = &expr.kind {
            if let HirLValue::Local(id) = &assign.target {
                let acquires = (self.acquires)(&assign.value);
                let tally = self.stores.entry(*id).or_insert(StoreTally {
                    count: 0,
                    all_acquire: true,
                });
                tally.count += 1;
                tally.all_acquire &= acquires;
            }
        }
        walk_hir_expr(self, expr);
    }
}
