//! CSE write tracking — the position-sensitive availability model (F2).
//!
//! A CSE candidate is only stable across occurrences that all precede the
//! first write to any of its operands. [`WriteWindow`] records, per
//! binding, the earliest statement index that (transitively) writes it;
//! [`WriteWindow::visible_at`] then yields the bindings written at-or-
//! before a given position — exactly the set [`super::key::build_key`]
//! rejects at that position. Occurrences before the first write share one
//! write-free window; an occurrence after it forms no key and is left
//! alone (its value would not be stable back to the hoist point).

use std::collections::{HashMap, HashSet};

use axle_hir::visitor::{walk_hir_expr, HirVisit};
use axle_hir::{
    record_binding_write, HirBlock, HirExpr, HirExprKind, HirLValue, HirStmt, LocalId, ParamId,
};

use axle_hir_facts::place::addr_taken::AddressTaken;

/// Locals / params a position gates against — a value reading any of these
/// is not stable there, so it is never CSE'd at that position.
#[derive(Default)]
pub(super) struct BlockWrites {
    pub(super) locals: HashSet<LocalId>,
    pub(super) params: HashSet<ParamId>,
}

/// The earliest statement index that writes each binding in a block. A
/// binding absent from the map is never written (available block-wide).
pub(super) struct WriteWindow {
    first_local: HashMap<LocalId, usize>,
    first_param: HashMap<ParamId, usize>,
}

impl WriteWindow {
    /// Scan `block`'s statements in order, recording the first index that
    /// (transitively) writes each binding — a nested `if` / loop that
    /// writes `r` attributes the write to the enclosing top-level index.
    ///
    /// `addr_taken` closes the enclosing-scope aliasing hole: a statement
    /// that writes memory (a store through a place, a call, an allocation)
    /// may reach a binding whose `&x` escaped an outer scope this block never
    /// shows, so every address-taken binding is marked written at that
    /// statement's index — a candidate reading one is then not merged across
    /// the store (see [`axle_hir_facts::place::addr_taken`]).
    pub(super) fn build(block: &HirBlock, addr_taken: &AddressTaken) -> Self {
        let mut first_local: HashMap<LocalId, usize> = HashMap::new();
        let mut first_param: HashMap<ParamId, usize> = HashMap::new();
        for (i, stmt) in block.stmts.iter().enumerate() {
            let w = stmt_binding_writes(stmt);
            for l in w.locals {
                first_local.entry(l).or_insert(i);
            }
            for p in w.params {
                first_param.entry(p).or_insert(i);
            }
            // A memory write reachable only through an escaped pointer leaves
            // no binding target in `w`; poison the address-taken set instead.
            if !addr_taken.is_empty() && stmt_writes_memory(stmt) {
                for &l in &addr_taken.locals {
                    first_local.entry(l).or_insert(i);
                }
                for &p in &addr_taken.params {
                    first_param.entry(p).or_insert(i);
                }
            }
        }
        Self {
            first_local,
            first_param,
        }
    }

    /// The bindings written at or before statement `i` — those a candidate
    /// occurring at `i` may not read (its value would not be stable back to
    /// the hoist point before the first occurrence).
    pub(super) fn visible_at(&self, i: usize) -> BlockWrites {
        BlockWrites {
            locals: self
                .first_local
                .iter()
                .filter(|&(_, &w)| w <= i)
                .map(|(&l, _)| l)
                .collect(),
            params: self
                .first_param
                .iter()
                .filter(|&(_, &w)| w <= i)
                .map(|(&p, _)| p)
                .collect(),
        }
    }
}

/// The `(locals, params)` binding-write set of a single statement's
/// subtree (transitive — a nested `if` / loop that writes `r` counts).
fn stmt_binding_writes(stmt: &HirStmt) -> BlockWrites {
    struct Writes {
        locals: HashSet<LocalId>,
        params: HashSet<ParamId>,
    }
    impl HirVisit for Writes {
        fn visit_expr(&mut self, e: &HirExpr) {
            record_binding_write(e, &mut self.locals, &mut self.params);
            walk_hir_expr(self, e);
        }
    }
    let mut w = Writes {
        locals: HashSet::new(),
        params: HashSet::new(),
    };
    w.visit_stmt(stmt);
    BlockWrites {
        locals: w.locals,
        params: w.params,
    }
}

/// `true` when `stmt`'s subtree can write memory an escaped pointer might
/// route to an address-taken binding: a store through a place
/// (`obj.f = …` / `arr[i] = …` / `*p = …`), a call (which may write through
/// any pointer it was handed, or a global), or an allocation (its
/// constructor runs arbitrary code). CSE holds no purity facts, so every
/// call counts — the cost of a false positive is a missed merge, never a
/// stale value.
fn stmt_writes_memory(stmt: &HirStmt) -> bool {
    struct MemWrite {
        found: bool,
    }
    impl MemWrite {
        fn is_place(lvalue: &HirLValue) -> bool {
            matches!(
                lvalue,
                HirLValue::Field { .. } | HirLValue::Index { .. } | HirLValue::Deref(_)
            )
        }
    }
    impl HirVisit for MemWrite {
        fn visit_expr(&mut self, e: &HirExpr) {
            if self.found {
                return;
            }
            self.found = match &e.kind {
                HirExprKind::Assign(a) => Self::is_place(&a.target),
                HirExprKind::Compound(c) => Self::is_place(&c.target),
                HirExprKind::IncDec(d) => Self::is_place(&d.target),
                HirExprKind::Call(_)
                | HirExprKind::HeapAlloc(_)
                | HirExprKind::StackAlloc(_)
                | HirExprKind::ArenaAlloc(_)
                | HirExprKind::SharedAlloc(_) => true,
                _ => false,
            };
            if self.found {
                return;
            }
            walk_hir_expr(self, e);
        }
    }
    let mut m = MemWrite { found: false };
    m.visit_stmt(stmt);
    m.found
}
