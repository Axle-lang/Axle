//! A struct literal that takes some fields over and carries others, read off
//! real front-end output: the value is released over the fields it took, and a
//! field it carries is neither released by its destructor nor by a store that
//! displaces it, until a store of a fresh object takes it over.

use axle_hir::expr::{HirExprKind, HirLValue};
use axle_hir::stmt::HirStmtKind;

use crate::tests;

/// The class the literals hold and the struct of two of them.
const TWO: &str = "class Node {
    pub n : i32;
    Node(n : i32) { self.n = n; }
}
struct Two { a : Node; b : Node; }
fn keep(n : i32) : Node { return new Node(n); }
";

/// `true` for the store that empties a field before its holder's destructor.
fn empties_a_field(kind: &HirStmtKind) -> bool {
    let HirStmtKind::Expression(e) = kind else {
        return false;
    };
    let HirExprKind::Assign(store) = &e.kind else {
        return false;
    };
    matches!(store.target, HirLValue::Field { .. })
        && matches!(store.value.kind, HirExprKind::NullLiteral)
}

/// `true` for `if (flag) { … }` around the store that empties a carried field:
/// the field is emptied only while it still holds the value it was carried with.
fn empties_a_field_while_carried(kind: &HirStmtKind) -> bool {
    let HirStmtKind::If(guard) = kind else {
        return false;
    };
    let guarded_by_a_name = matches!(guard.condition.kind, HirExprKind::Local(_));
    guarded_by_a_name
        && guard
            .then_block
            .stmts
            .iter()
            .any(|stmt| empties_a_field(&stmt.kind))
}

/// The value a statement `name = <bool>;` writes, when it is one.
fn bool_written(kind: &HirStmtKind) -> Option<bool> {
    let HirStmtKind::Expression(e) = kind else {
        return None;
    };
    let HirExprKind::Assign(store) = &e.kind else {
        return None;
    };
    let HirLValue::Local(_) = store.target else {
        return None;
    };
    let HirExprKind::BoolLiteral(value) = store.value.kind else {
        return None;
    };
    Some(value)
}

/// `flag = false;`: the field is taken over.
fn takes_the_field_over(kind: &HirStmtKind) -> bool {
    bool_written(kind) == Some(false)
}

/// `flag = true;`: the field holds a value it does not own again.
fn carries_the_field_again(kind: &HirStmtKind) -> bool {
    bool_written(kind) == Some(true)
}

fn runs_a_stack_destructor(kind: &HirStmtKind) -> bool {
    matches!(kind, HirStmtKind::StackDtor { .. })
}

fn drops_an_object(kind: &HirStmtKind) -> bool {
    matches!(kind, HirStmtKind::DropOwnedObject { .. })
}

/// Compiles `TWO` followed by `user`, and counts the statements of `function`
/// that `counted` accepts.
fn count_in(user: &str, function: &str, counted: fn(&HirStmtKind) -> bool) -> usize {
    let program = tests::analyze_code_uninlined(&format!("{TWO}{user}"));
    tests::count_stmts(&program, function, counted)
}

const MIXED: &str = "fn mixed(n : i32) : i32 {
    let named : Node = keep(n);
    let two : Two = Two { a: new Node(n), b: named };
    return two.a.n + two.b.n;
}
";

/// The literal took `a` and carries `b`: `b` is emptied and the destructor
/// runs over the rest, where nothing released the value at all.
#[test]
fn test_carried_fields_a_mixed_literal_empties_the_carried_field_then_runs_its_destructor() {
    assert_eq!(
        count_in(MIXED, "mixed", runs_a_stack_destructor),
        1,
        "the field the literal took is released through the destructor"
    );
    assert_eq!(
        count_in(MIXED, "mixed", empties_a_field),
        1,
        "the carried field is emptied first, so its owner's release is the only one"
    );
}

/// A literal that takes every field over runs its destructor over all of them.
#[test]
fn test_carried_fields_a_fresh_literal_empties_nothing() {
    let fresh = "fn fresh(n : i32) : i32 {
    let two : Two = Two { a: new Node(n), b: new Node(n) };
    return two.a.n + two.b.n;
}
";
    assert_eq!(count_in(fresh, "fresh", runs_a_stack_destructor), 1);
    assert_eq!(count_in(fresh, "fresh", empties_a_field), 0);
}

/// A literal that takes nothing over owes no release: every field is its
/// owner's.
#[test]
fn test_carried_fields_a_literal_carrying_every_field_gets_no_destructor() {
    let carried = "fn carried(n : i32) : i32 {
    let x : Node = keep(n);
    let y : Node = keep(n);
    let two : Two = Two { a: x, b: y };
    return two.a.n + two.b.n;
}
";
    assert_eq!(count_in(carried, "carried", runs_a_stack_destructor), 0);
}

/// `if (flag) { … }` around the release of an object.
fn releases_an_object_behind_a_flag(kind: &HirStmtKind) -> bool {
    let HirStmtKind::If(guard) = kind else {
        return false;
    };
    let guarded = &guard.then_block.stmts;
    guarded.iter().any(|stmt| drops_an_object(&stmt.kind))
}

/// The first value of a carried field is `named`'s, released under its own name; the
/// next ones are the struct's. The flag tells them apart at each store. A field the
/// literal took needs no flag.
#[test]
fn test_carried_fields_a_store_releases_what_it_displaces_once_the_field_is_taken_over() {
    let store = |b: &str| {
        format!(
            "fn scenario(n : i32) : i32 {{
    let named : Node = keep(n);
    var two : Two = Two {{ a: new Node(n), b: {b} }};
    two.b = new Node(3);
    return two.a.n + named.n;
}}
"
        )
    };
    let guarded = |b: &str| count_in(&store(b), "scenario", releases_an_object_behind_a_flag);
    assert_eq!(guarded("named"), 1);
    assert_eq!(guarded("new Node(n)"), 0);
}

/// `seen` reads the struct's own object across the second store: neither ends it, since
/// nothing tells `seen` whether `named` releases what it reads.
#[test]
fn test_carried_fields_a_store_leaves_what_a_name_still_reads() {
    let source = "fn scenario(n : i32) : i32 {
    let named : Node = keep(n);
    var two : Two = Two { a: new Node(n), b: named };
    two.b = new Node(3);
    let seen = two.b;
    two.b = new Node(4);
    return named.n + seen.n;
}
";
    let released = count_in(source, "scenario", drops_an_object);
    assert_eq!(released, 1, "`named` alone");
}

/// `old` reads a value `named` releases: the store gives it no release of its own.
#[test]
fn test_carried_fields_a_reader_of_a_carried_value_is_not_given_its_release() {
    let read_before = |b: &str| {
        let source = format!(
            "fn scenario(n : i32) : i32 {{
    let named : Node = keep(n);
    var two : Two = Two {{ a: new Node(n), b: {b} }};
    let old = two.b;
    two.b = new Node(3);
    return named.n + old.n;
}}
"
        );
        count_in(&source, "scenario", drops_an_object)
    };
    assert_eq!(read_before("named"), 1, "`named` alone");
    assert_eq!(
        read_before("keep(n)"),
        2,
        "`named`, and `old` for the displaced one"
    );
}

/// `stored` with `value` written into the field its literal carried.
fn store_of(value: &str) -> String {
    format!(
        "fn stored(n : i32) : i32 {{
    let named : Node = keep(n);
    let other : Node = keep(n);
    var two : Two = Two {{ a: new Node(n), b: named }};
    two.b = {value};
    return two.a.n + named.n;
}}
"
    )
}

/// A field no store names holds the carried value at every exit: it is emptied
/// with no flag to read.
#[test]
fn test_carried_fields_a_field_no_store_names_is_emptied_unconditionally() {
    assert_eq!(count_in(MIXED, "mixed", empties_a_field_while_carried), 0);
    assert_eq!(count_in(MIXED, "mixed", empties_a_field), 1);
}

/// A store of a fresh object takes the carried field over: the exit empties
/// the field only while its flag says it still holds the carried value, and the
/// store clears the flag, so the destructor releases what the store put there.
#[test]
fn test_carried_fields_a_fresh_store_takes_the_carried_field_over() {
    let source = store_of("new Node(3)");
    assert_eq!(
        count_in(&source, "stored", empties_a_field_while_carried),
        1,
        "the exit empties the field behind its flag"
    );
    assert_eq!(
        count_in(&source, "stored", takes_the_field_over),
        1,
        "the store clears the flag after it runs"
    );
}

/// A store of a value another name owns gives the field back to a value the
/// struct does not own: the flag is set again, and the exit empties the field.
#[test]
fn test_carried_fields_a_store_of_a_named_value_leaves_the_field_carried() {
    let source = store_of("other");
    assert_eq!(
        count_in(&source, "stored", empties_a_field_while_carried),
        1
    );
    assert_eq!(
        count_in(&source, "stored", takes_the_field_over),
        0,
        "a value with an owner of its own is never handed to the destructor"
    );
    assert!(count_in(&source, "stored", carries_the_field_again) >= 1);
}

/// A store on one path only: the flag decides at the exit which value the field
/// holds, so the store's branch clears it and the exit reads it.
#[test]
fn test_carried_fields_a_store_on_one_path_is_read_through_the_flag() {
    let source = "fn once(n : i32, take : bool) : i32 {
    let named : Node = keep(n);
    var two : Two = Two { a: new Node(n), b: named };
    if (take) { two.b = new Node(3); }
    return two.a.n + named.n;
}
";
    assert_eq!(count_in(source, "once", empties_a_field_while_carried), 1);
    assert_eq!(count_in(source, "once", takes_the_field_over), 1);
}
