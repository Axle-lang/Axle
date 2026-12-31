//! Tests of the walker's side of the count rule: what it states of a name, what it
//! registers for the answer, and that an answer nobody could balance becomes an error.

use axle_common::Mutability;
use axle_hir_core::ids::{HirNodeId, TypeId};
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirExpr, HirExprKind};

use super::*;
use crate::hir_passes::memory::drop_insertion::ledger::release::{Backed, Withheld};
use crate::hir_passes::memory::drop_insertion::test_support::with_walker;

const SOURCE: LocalId = LocalId::new(0);
const NAME: LocalId = LocalId::new(1);

fn at() -> Span {
    Span::new(4, 9)
}

fn shared() -> HirType {
    HirType::HeapShared(Box::new(HirType::User(TypeId::new(1))))
}

/// `let name = source;`.
fn alias_of_the_source() -> HirVariableDecl {
    let source = HirExpr::new(
        HirNodeId::new(0),
        at(),
        shared(),
        HirExprKind::Local(SOURCE),
    );
    HirVariableDecl {
        init: Some(source),
        ..never_filled()
    }
}

/// `let name : Shared<T>;`.
fn never_filled() -> HirVariableDecl {
    HirVariableDecl {
        local: NAME,
        name: "name".into(),
        ty: shared(),
        init: None,
        mutability: Mutability::Mutable,
    }
}

fn declared(decl: HirVariableDecl) -> StrongNames {
    let stmt = HirStmt::new(HirStmtKind::VariableDecl(decl), at());
    StrongNames::of(&HirBlock::new(vec![stmt], at()))
}

/// Settle names with `act` in one open block, and count what the block owes at its end.
fn owed_after(act: impl FnOnce(&mut Walker<'_>)) -> usize {
    let mut owed = 0;
    let errors = with_walker(|w| {
        w.exits.open().expect("a serial is available");
        w.local_tys.extend([(SOURCE, shared()), (NAME, shared())]);
        act(w);
        owed = w.exits.close().expect("the block is open").len();
    });
    assert!(
        errors.is_empty(),
        "nothing is reported before the close: {errors:?}"
    );
    owed
}

#[test]
fn test_settle_declared_count_an_alias_or_an_empty_name_gives_one_back() {
    assert_eq!(
        owed_after(|w| w.settle_declared_count(&alias_of_the_source())),
        1
    );
    assert_eq!(owed_after(|w| w.settle_declared_count(&never_filled())), 1);
}

/// The two halves of a dropped pair go together: no raise was written, no return is.
#[test]
fn test_settle_declared_count_a_dropped_pair_owes_nothing() {
    let owed = owed_after(|w| {
        w.net_zero_pairs.insert(NAME);
        w.settle_declared_count(&alias_of_the_source());
    });
    assert_eq!(owed, 0);
}

/// Moved into a callee, a counted name is only lent: its count is still its own. A
/// transition takes the count itself.
#[test]
fn test_settle_count_a_move_keeps_the_count_and_a_transition_takes_it() {
    let after = |why| {
        owed_after(|w| {
            let _ = w.releases.withhold(Backed::Local(NAME), why);
            w.settle_binder_count(NAME);
        })
    };
    assert_eq!(after(Withheld::MovedOut), 1);
    assert_eq!(after(Withheld::TransitionConsumed), 0);
}

/// The `finally` a `return` copies declares its names again: one count each time it runs.
#[test]
fn test_settle_declared_count_each_copy_of_a_body_gives_its_own_back() {
    let owed = owed_after(|w| {
        w.settle_declared_count(&alias_of_the_source());
        w.settle_declared_count(&alias_of_the_source());
        w.close_counts(&declared(alias_of_the_source()));
    });
    assert_eq!(owed, 2);
}

/// A count that came with the value while its return was dropped would never be given
/// back: the body is refused, at the declaration, and nothing is registered.
#[test]
fn test_close_counts_reports_a_contradiction_where_the_name_is_declared() {
    let errors = with_walker(|w| {
        w.exits.open().expect("a serial is available");
        w.net_zero_pairs.insert(NAME);
        w.settle_declared_count(&never_filled());
        let owed = w.exits.close().expect("the block is open");
        assert!(owed.is_empty());
        w.close_counts(&declared(never_filled()));
    });
    let [error] = errors.as_slice() else {
        panic!("one name is refused once: {errors:?}");
    };
    assert_eq!(error.span, at());
}

/// A name the walk went past without a word is a count nobody gives back.
#[test]
fn test_close_counts_reports_a_name_nobody_settled() {
    let errors = with_walker(|w| w.close_counts(&declared(never_filled())));
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!(errors[0].span, at());
}

/// Only strong names are asked for: a weak one has a storage of its own to release.
#[test]
fn test_strong_names_leaves_out_what_takes_no_strong_count() {
    let weak = HirVariableDecl {
        ty: HirType::HeapWeak(Box::new(HirType::User(TypeId::new(1)))),
        ..never_filled()
    };
    let number = HirVariableDecl {
        ty: HirType::I32,
        ..never_filled()
    };
    let nullable = HirVariableDecl {
        ty: HirType::Nullable(Box::new(shared())),
        ..never_filled()
    };
    assert!(declared(weak).declared.is_empty());
    assert!(declared(number).declared.is_empty());
    assert_eq!(declared(nullable).declared.len(), 1);
}
