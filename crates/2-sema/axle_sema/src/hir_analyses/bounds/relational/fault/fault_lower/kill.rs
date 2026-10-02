//! Guard-*invalidation* for conditional-fault elision: the set of index /
//! receiver bindings a statement's subtree may write. A dominating
//! `i < recv.len()` guard is killed for everything after the first statement
//! that reassigns `i` or `recv` (or takes their address), so a loop-header guard
//! is never trusted past the increment that invalidates it.

use std::collections::HashSet;

use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{FunctionId, HirExpr, HirExprKind, HirLValue, HirStmt};

use crate::hir_analyses::relational::fault_lower::{binding, call_fid, Binding};
use crate::hir_analyses::relational::grow::MethodTable;

/// The bindings a statement's whole subtree may write — the target of an
/// assignment / compound-assignment / `++`/`--`, and any binding whose address
/// it takes (`&x` can alias a later mutation). A guard mentioning any of these
/// is killed for the statements that follow, so a loop-header guard is never
/// trusted past the increment that invalidates it. Conservative by construction:
/// an address-of or an assignment on *any* path drops the guard, never the reverse.
pub(super) fn assigned_bindings(s: &HirStmt) -> HashSet<Binding> {
    struct W(HashSet<Binding>);
    impl W {
        fn note_lvalue(&mut self, lv: &HirLValue) {
            if let HirLValue::Local(id) = lv {
                self.0.insert(Binding::Local(id.0));
            } else if let HirLValue::Param(id) = lv {
                self.0.insert(Binding::Param(id.0));
            }
        }
    }
    impl HirVisit for W {
        fn visit_expr(&mut self, e: &HirExpr) {
            if let HirExprKind::Assign(a) = &e.kind {
                self.note_lvalue(&a.target);
            } else if let HirExprKind::Compound(c) = &e.kind {
                self.note_lvalue(&c.target);
            } else if let HirExprKind::IncDec(i) = &e.kind {
                self.note_lvalue(&i.target);
            } else if let HirExprKind::AddrOf(inner) = &e.kind {
                if let Some(b) = binding(inner) {
                    self.0.insert(b);
                }
            }
            walk_hir_expr(self, e);
        }
    }
    let mut w = W(HashSet::new());
    walk_hir_stmt(&mut w, s);
    w.0
}

/// `true` when `s`'s subtree may change *some* container's length field through a
/// channel the binding-level [`assigned_bindings`] kill cannot see — so **every**
/// length-guard `i < recv.len()` in force must be dropped, not just the ones that
/// name a reassigned binding.
///
/// The two channels a snapshot `recv.len()` bound can be silently invalidated by:
/// - a **call to anything but a recognised pure accessor** — a length accessor or
///   a bounded read (both side-effect-free). Any other callee (`list.clear()`,
///   `list.removeAt(j)`, a constructor, an unresolved / native / indirect target)
///   may shrink a container reached through an alias or the heap, so the length a
///   guard was proven against no longer holds;
/// - a **store to a struct field or through a pointer** (`self.len = 0`,
///   `*p = 0`) — which may write a length field, possibly through an alias.
///
/// An element store (`data[i] = v`, a `HirLValue::Index`) is *not* invalidating —
/// it changes contents, never the logical length. `pure` is the set of
/// recognised pure-accessor `FunctionId`s (length accessors ∪ bounded reads);
/// `table` resolves a `Method` call to its monomorphised `FunctionId`.
/// Conservative by construction: an unresolved or unrecognised call on *any* path
/// drops every guard, never the reverse — a wrong elision is an out-of-bounds read.
pub(super) fn invalidates_all_guards(
    s: &HirStmt,
    pure: &HashSet<FunctionId>,
    table: &MethodTable,
) -> bool {
    struct W<'a> {
        pure: &'a HashSet<FunctionId>,
        table: &'a MethodTable,
        hit: bool,
    }
    impl W<'_> {
        fn note_store(&mut self, lv: &HirLValue) {
            if matches!(lv, HirLValue::Field { .. } | HirLValue::Deref(_)) {
                self.hit = true;
            }
        }
    }
    impl HirVisit for W<'_> {
        fn visit_expr(&mut self, e: &HirExpr) {
            if self.hit {
                return;
            }
            if let HirExprKind::Call(c) = &e.kind {
                // A pure length-accessor / bounded-read call mutates nothing; any
                // other resolved callee — or an unresolved / indirect / native one
                // (`call_fid` → `None`, e.g. a `Constructor` target) — may shrink a
                // container and invalidates every snapshot length bound.
                let is_pure = call_fid(c, self.table).is_some_and(|f| self.pure.contains(&f));
                if !is_pure {
                    self.hit = true;
                    return;
                }
            } else if let HirExprKind::Assign(a) = &e.kind {
                self.note_store(&a.target);
            } else if let HirExprKind::Compound(c) = &e.kind {
                self.note_store(&c.target);
            } else if let HirExprKind::IncDec(d) = &e.kind {
                // `self.len--` shrinks a length field through a field lvalue.
                self.note_store(&d.target);
            }
            walk_hir_expr(self, e);
        }
    }
    let mut w = W {
        pure,
        table,
        hit: false,
    };
    walk_hir_stmt(&mut w, s);
    w.hit
}
