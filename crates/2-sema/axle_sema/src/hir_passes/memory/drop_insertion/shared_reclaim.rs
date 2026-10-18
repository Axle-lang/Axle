//! A `Shared<T>` local overwritten with a fresh reference releases the count it
//! held.
//!
//! `p = new shared T(..)` stores a reference that arrives with a count of its
//! own and displaces the one `p` held. `refcount_balance` pairs a store with a
//! dec only when the right-hand side aliases a live reference (`p = q`); a
//! fresh value has no such pair, so nothing else releases the displaced count
//! and a loop that rebinds `p` keeps every intermediate object alive.
//!
//! Each store snapshots the old reference, runs, and decrements the snapshot:
//! the new value is computed first, so a right-hand side that reads `p` sees
//! the old object, and a throwing one leaves `p` to the unwind path that still
//! holds its scope entry. Only a name with a live scope entry qualifies — the
//! entry is the proof the binding owns a count at all — and only a right-hand
//! side whose count is provably its own (`classify_init` answers `SoleOwner`
//! for a fresh allocation, a call or `null`; a conditional that may yield an
//! alias is left alone, which leaks instead of double-freeing).
//!
//! Entry: the author's body, with `refcount_balance` already run. Exit: every
//! qualifying store is followed by the release of the reference it displaced.

use axle_hir::{HirBlock, HirExpr, HirExprKind, HirStmt, HirStmtKind, LocalId, NodeBuilder};
use axle_hir_facts::ownership::rc::{classify_init, RcInitSource};

use super::Walker;

impl Walker<'_> {
    /// The strong `Shared<T>` local `expr` overwrites with a count of its own,
    /// when it is such a store of a name that still owes a scope-exit release.
    pub(super) fn superseding_shared_store(&self, expr: &HirExpr) -> Option<LocalId> {
        let HirExprKind::Assign(assign) = &expr.kind else {
            return None;
        };
        let local = assign.target.as_local()?;
        let holds_strong_count = self
            .local_tys
            .get(&local)
            .is_some_and(|ty| ty.is_strong_refcounted());
        let fresh = matches!(
            assign.value.kind,
            HirExprKind::SharedAlloc(_) | HirExprKind::Call(_) | HirExprKind::NullLiteral
        ) && matches!(
            classify_init(&assign.value, &self.local_tys),
            RcInitSource::SoleOwner
        );
        let owes_release = self
            .scopes
            .iter()
            .flat_map(|scope| scope.releases())
            .any(|owed| owed == local);
        (holds_strong_count && fresh && owes_release).then_some(local)
    }

    /// `p = v;` → `let old = p; p = v; dec(old);`.
    pub(super) fn release_superseded_shared(
        &mut self,
        local: LocalId,
        store: HirStmt,
        out: &mut Vec<HirStmt>,
    ) {
        let span = store.span;
        let Some(ty) = self.local_tys.get(&local).cloned() else {
            self.handle_stmt(store, out);
            return;
        };
        let held = self.build_expr(span, ty, HirExprKind::Local(local));
        let (superseded, snapshot) = self.hoist_into_temp(held, span);
        out.push(snapshot);
        self.handle_stmt(store, out);
        let release = self.mk_dec_stmt(superseded, span);
        out.push(release);
    }

    /// Move a store parked in `block`'s result into its statements, where
    /// [`Walker::handle_accumulator_stmt`] reaches it. The store is `Unit`, so
    /// the block yields the same value without it.
    pub(super) fn settle_shared_tail(&self, block: &mut HirBlock) {
        let parked = block
            .result
            .as_deref()
            .and_then(|result| self.superseding_shared_store(result));
        if parked.is_none() {
            return;
        }
        if let Some(result) = block.result.take() {
            let span = result.span;
            block
                .stmts
                .push(HirStmt::new(HirStmtKind::Expression(*result), span));
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_hir::visitor::{walk_hir_expr, HirVisit};
    use axle_hir::{HirExpr, HirExprKind, HirFunction};

    use crate::tests;

    /// The number of `RefcountDec` nodes in `main`, nested blocks included.
    fn releases_in_main(body: &str) -> usize {
        #[derive(Default)]
        struct Count {
            decs: usize,
        }
        impl HirVisit for Count {
            fn visit_expr(&mut self, expr: &HirExpr) {
                if matches!(expr.kind, HirExprKind::RefcountDec { .. }) {
                    self.decs += 1;
                }
                walk_hir_expr(self, expr);
            }
        }
        let source = format!(
            "class G {{ v : i32; constructor(v : i32) {{ self.v = v; }} }}
fn main() : i32 {{
{body}
    return 0;
}}
"
        );
        let program = tests::analyze_code_uninlined(&source);
        let main: &HirFunction = program
            .functions
            .iter()
            .find(|f| f.name == "main")
            .expect("the fixture declares main");
        let mut count = Count::default();
        count.visit_block(&main.body);
        count.decs
    }

    /// `p = new shared G(2)` displaces the reference `p` held: that release and
    /// the scope-exit one for the final value. A store that releases nothing
    /// leaves the scope-exit dec alone.
    #[test]
    fn test_fresh_store_releases_the_displaced_reference() {
        let body = "    let mut p : Shared<G> = new shared G(1);
    p = new shared G(2);";
        assert_eq!(releases_in_main(body), 2);
    }

    /// The same store parked in the tail of an `if` is settled into its block.
    #[test]
    fn test_fresh_store_in_a_block_tail_releases_the_displaced_reference() {
        let body = "    let mut p : Shared<G> = new shared G(1);
    let c : bool = true;
    if (c) { p = new shared G(2); }";
        assert_eq!(releases_in_main(body), 2);
    }

    /// A loop rebinding the name releases one displaced reference per
    /// iteration site, plus the final value at scope exit.
    #[test]
    fn test_fresh_store_in_a_loop_releases_the_displaced_reference() {
        let body = "    let mut p : Shared<G> = new shared G(0);
    for (i of 0..3) { p = new shared G(i); }";
        assert_eq!(releases_in_main(body), 2);
    }

    /// `p = q` is paired by `refcount_balance` (the displaced reference) and
    /// both names still owe their scope-exit release: three in all. Losing
    /// `p`'s entry leaves two.
    #[test]
    fn test_alias_store_keeps_both_scope_exit_releases() {
        let body = "    let mut p : Shared<G> = new shared G(1);
    let q : Shared<G> = new shared G(2);
    p = q;";
        assert_eq!(releases_in_main(body), 3);
    }
}
