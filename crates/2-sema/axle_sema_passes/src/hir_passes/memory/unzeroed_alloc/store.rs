//! `buffer[index] = value;` at a body's top level — the one store shape every
//! fill matcher reads, whatever loop carries it.

use axle_hir_core::ids::LocalId;

use axle_hir::expr::{HirAssignExpr, HirExpr, HirExprKind, HirLValue};
use axle_hir::stmt::{HirStmt, HirStmtKind};

use super::local_uses;
use super::quiet_callees::QuietCallees;
use super::target::FillTarget;

/// The two sides of a statement `buffer[index] = value;`.
pub(super) struct IndexedStore<'a> {
    pub(super) index: &'a HirExpr,
    pub(super) value: &'a HirExpr,
}

impl<'a> IndexedStore<'a> {
    /// `stmt` read as a store through `buffer[index]`, or `None` for any other
    /// shape.
    pub(super) fn of(stmt: &'a HirStmt, buffer: LocalId) -> Option<IndexedStore<'a>> {
        let HirStmtKind::Expression(expr) = &stmt.kind else {
            return None;
        };
        let HirExprKind::Assign(HirAssignExpr { target, value }) = &expr.kind else {
            return None;
        };
        let HirLValue::Index { receiver, idx, .. } = target else {
            return None;
        };
        let HirExprKind::Local(stored_into) = receiver.kind else {
            return None;
        };
        (stored_into == buffer).then_some(IndexedStore { index: idx, value })
    }

    /// `true` when the stored value is one a fill may write before every cell
    /// is: it never reads `buffer`, and it only reads and calls quiet functions.
    ///
    /// A call that raises mid-fill leaves the tail of the buffer raw for a
    /// `catch` to read, which no statement-level divert check sees; a call that
    /// cannot raise or suspend is harmless.
    pub(super) fn value_is_safe_mid_fill(&self, buffer: LocalId, quiet: &QuietCallees) -> bool {
        let quiet_only = self
            .value
            .is_read_only_but_for_quiet_calls(&|callee| quiet.holds(callee));
        quiet_only && !local_uses::expr_references_local(self.value, buffer)
    }
}

/// What makes the index of a fill's one store acceptable: the one thing the
/// one-level and two-level fills disagree on.
pub(super) trait StoreIndexRule {
    /// `true` when the fill's proof lets the store write at `index`.
    fn accepts(&self, index: &HirExpr) -> bool;

    /// Told of each statement that is not a store and does not name the buffer,
    /// in body order, so a rule can learn what the body declares before its store.
    fn note_unrelated(&mut self, _stmt: &HirStmt) {}
}

impl FillTarget {
    /// `true` when `stmts` hold exactly one top-level `buffer[index] = value`
    /// whose index `rule` accepts and whose value is safe to write mid-fill
    /// ([`IndexedStore::value_is_safe_mid_fill`]), and no other statement
    /// touches the buffer.
    pub(super) fn is_stored_once_by(
        self,
        stmts: &[HirStmt],
        rule: &mut impl StoreIndexRule,
        quiet: &QuietCallees,
    ) -> bool {
        let mut stores = 0usize;
        for stmt in stmts {
            match IndexedStore::of(stmt, self.local) {
                Some(store) => {
                    let writable = rule.accepts(store.index)
                        && store.value_is_safe_mid_fill(self.local, quiet);
                    if !writable {
                        return false;
                    }
                    stores += 1;
                }
                None => {
                    if local_uses::stmt_references_local(stmt, self.local) {
                        return false;
                    }
                    rule.note_unrelated(stmt);
                }
            }
        }
        stores == 1
    }
}
