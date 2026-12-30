//! A `Shared<T>` local overwritten with a fresh reference releases the count it
//! held.
//!
//! `p = share new T(..)` stores a reference that arrives with a count of its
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
//! side whose count is provably its own ([`HirExpr::arrives_with_a_count`], or a
//! conditional whose every path does; one that may yield an alias is left alone,
//! which leaks instead of double-freeing).
//!
//! A store into a `Shared<T>` **field** (`h.cur = v`) displaces a count the same
//! way: every value reaching such a field arrives with a count of its own
//! (`refcount_balance` raises an alias, a fresh value brings one), so the field
//! holds one and the store must release it. It is snapshotted and released the
//! same way. Two shapes are left alone, each a leak rather than a release of
//! something unknown: a receiver that cannot be read twice without acting (an
//! index, a call), and a store the field-store rule (`FieldStoreRule`) reads as
//! a slot's first fill — a constructor's own fields and those of a container
//! `ctor_inline` spliced into the body, which hold no value before it.
//!
//! Entry: the author's body, with `refcount_balance` already run. Exit: every
//! qualifying store is followed by the release of the reference it displaced.

use axle_hir_core::ids::LocalId;
use axle_hir_core::ops::CastKind;
use axle_hir_core::ty::HirType;

use axle_hir::build::NodeBuilder;
use axle_hir::expr::{HirExpr, HirExprKind, HirFieldExpr, HirLValue};
use axle_hir::stmt::HirStmt;

use axle_sema_facts::ownership::rc::{branch_owns_its_count, classify_init, RcInitSource};

use crate::hir_passes::memory::drop_insertion::walk::walker::Walker;

impl Walker<'_> {
    /// The strong `Shared<T>` local `expr` overwrites with a count of its own,
    /// when it is such a store of a name that still owes a scope-exit release.
    pub(in super::super) fn superseding_shared_store(&self, expr: &HirExpr) -> Option<LocalId> {
        let HirExprKind::Assign(assign) = &expr.kind else {
            return None;
        };
        let local = assign.target.as_local()?;
        let holds_strong_count = self
            .local_tys
            .get(&local)
            .is_some_and(|ty| ty.is_strong_refcounted());
        let fresh_leaf = assign.value.arrives_with_a_count()
            && matches!(
                classify_init(&assign.value, &self.local_tys),
                RcInitSource::SoleOwner
            );
        let fresh = fresh_leaf || branch_owns_its_count(&assign.value, &self.local_tys);
        let owes_release = self
            .exits
            .entries()
            .any(|entry| entry.released_local() == Some(local));
        (holds_strong_count && fresh && owes_release).then_some(local)
    }

    /// `p = v;` → `let old = p; p = v; dec(old);`.
    pub(in super::super) fn release_superseded_shared(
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

    /// A read of the strong `Shared<T>` field `expr` overwrites, when it is a
    /// store whose displaced count this walk can release.
    pub(in super::super) fn superseded_shared_field(&self, expr: &HirExpr) -> Option<HirExpr> {
        let HirExprKind::Assign(assign) = &expr.kind else {
            return None;
        };
        let HirLValue::Field {
            receiver,
            index,
            origin,
            ..
        } = &assign.target
        else {
            return None;
        };
        // A `null` store carries the literal's type; the store's own type is the
        // field's.
        let field_ty = if assign.value.ty.is_strong_refcounted() {
            &assign.value.ty
        } else {
            &expr.ty
        };
        let holds_a_count = field_ty.is_strong_refcounted();
        let readable_again = peel_payload_view(receiver).is_binding_place();
        // The one door that knows whether the slot holds a value yet: a
        // constructor's own fields, and those of a container `ctor_inline`
        // spliced here, are filled before they are ever displaced.
        let straight_line = self.exits.depth() == 1;
        let displaces_a_value = self
            .field_stores
            .displaced_by(receiver, *origin, *index, straight_line)
            .is_ok();
        if !holds_a_count || !readable_again || !displaces_a_value {
            return None;
        }
        let read = HirExprKind::Field(HirFieldExpr::new(receiver.clone(), *index, *origin));
        // Read as `T | null` whatever the field declares: a slot no store has
        // filled yet holds the zero `zero_init` left (a derived class's
        // reference field nobody assigns), so the snapshot must neither be
        // loaded as non-null nor released without a null guard.
        let snapshot_ty = match field_ty {
            HirType::Nullable(_) => field_ty.clone(),
            _ => HirType::Nullable(Box::new(field_ty.clone())),
        };
        Some(HirExpr::new(expr.id, expr.span, snapshot_ty, read))
    }

    /// `h.f = v;` → `let old = h.f; h.f = v; dec(old);`.
    pub(in super::super) fn release_superseded_shared_field(
        &mut self,
        held: HirExpr,
        store: HirStmt,
        out: &mut Vec<HirStmt>,
    ) {
        let span = store.span;
        let superseded = self.snapshot_into_temp(held, span, out);
        self.handle_stmt(store, out);
        let release = self.mk_dec_stmt(superseded, span);
        out.push(release);
    }
}

/// The handle under a `Shared<T>` payload view (`b.item` reads `b as Box2`),
/// or `expr` itself: the view adds no step a second read could repeat.
fn peel_payload_view(expr: &HirExpr) -> &HirExpr {
    match &expr.kind {
        HirExprKind::Cast(cast) if matches!(cast.kind, CastKind::SharedPayload) => &cast.expr,
        _ => expr,
    }
}

#[cfg(test)]
mod tests {
    use axle_hir::expr::{HirExpr, HirExprKind};
    use axle_hir::program::HirFunction;
    use axle_hir::visitor::{walk_hir_expr, HirVisit};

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
            "class G {{ pub v : i32; G(v : i32) {{ self.v = v; }} }}
class H {{ pub held : Shared<G>; H() {{ self.held = share new G(0); }} }}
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

    /// `p = share new G(2)` displaces the reference `p` held: that release and
    /// the scope-exit one for the final value. A store that releases nothing
    /// leaves the scope-exit dec alone.
    #[test]
    fn test_fresh_store_releases_the_displaced_reference() {
        let body = "    var p : Shared<G> = share new G(1);
    p = share new G(2);";
        assert_eq!(releases_in_main(body), 2);
    }

    /// The same store parked in the tail of an `if` is settled into its block.
    #[test]
    fn test_fresh_store_in_a_block_tail_releases_the_displaced_reference() {
        let body = "    var p : Shared<G> = share new G(1);
    let c : bool = true;
    if (c) { p = share new G(2); }";
        assert_eq!(releases_in_main(body), 2);
    }

    /// A loop rebinding the name releases one displaced reference per
    /// iteration site, plus the final value at scope exit.
    #[test]
    fn test_fresh_store_in_a_loop_releases_the_displaced_reference() {
        let body = "    var p : Shared<G> = share new G(0);
    for (i of 0..3) { p = share new G(i); }";
        assert_eq!(releases_in_main(body), 2);
    }

    /// `share b` brings a count of its own, as `share new` does.
    #[test]
    fn test_store_of_a_shared_local_releases_the_displaced_reference() {
        let body = "    var p : Shared<G> = share new G(1);
    let b : G = new G(2);
    p = share b;";
        assert_eq!(releases_in_main(body), 2);
    }

    /// So does the count an `upgrade` raises: `q`, the displaced value and the final one.
    #[test]
    fn test_store_of_an_upgraded_handle_releases_the_displaced_reference() {
        let body = "    let q : Shared<G> = share new G(1);
    let w : Weak<G> = downgrade q;
    var p : Shared<G> | null = share new G(2);
    p = upgrade w;";
        assert_eq!(releases_in_main(body), 3);
    }

    /// `b` leaves on one path only, so a flag guards its release. The store that
    /// takes it also displaces a handle, and marks the flag once.
    #[test]
    fn test_store_of_a_flagged_local_marks_its_departure_once() {
        let body = "    var p : Shared<G> = share new G(1);
    let c : bool = p.v > 0;
    let b : G = new G(2);
    if (c) { p = share b; }";
        assert_eq!(releases_in_main(body), 2);
    }

    /// The same store into a field.
    #[test]
    fn test_field_store_of_a_flagged_local_marks_its_departure_once() {
        let body = "    let h : H = new H();
    let c : bool = h.held.v > 0;
    let b : G = new G(2);
    if (c) { h.held = share b; }";
        assert_eq!(releases_in_main(body), 1);
    }

    /// `p = q` is paired by `refcount_balance` (the displaced reference) and
    /// both names still owe their scope-exit release: three in all. Losing
    /// `p`'s entry leaves two.
    #[test]
    fn test_alias_store_keeps_both_scope_exit_releases() {
        let body = "    var p : Shared<G> = share new G(1);
    let q : Shared<G> = share new G(2);
    p = q;";
        assert_eq!(releases_in_main(body), 3);
    }
}
