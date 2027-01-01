//! An owner that is given away, stored or aliased on some paths only, read as
//! twins: each program is held to the releases its own exits owe, and the pair
//! shows which exit a store or a give-away moves.

use axle_hir::program::HirProgram;
use axle_hir::stmt::HirStmtKind;

use crate::tests;

const SINK: &str = "fn sink(own b : i64[]) : i64 { return b[0]; }\n";
const PACK: &str = "struct Pack { pub xs : i64[]; pub n : i64; }\n";
const MAIN: &str = "fn main() : i32 { return 0; }\n";

/// The array releases of `function`, in a program made of `body` and what it calls.
fn array_releases_in(function: &str, body: &str) -> usize {
    tests::array_releases_in(function, &format!("{SINK}{PACK}{body}"))
}

/// A buffer stored over on one branch only: the branch's store releases what it
/// displaces, and the scope end releases the buffer that stays.
#[test]
fn test_owner_replaced_on_one_branch_releases_what_the_branch_displaces() {
    let one_branch = "fn one(n : i64, c : bool) : i64 {
    var a : i64[] = new i64[n];
    if (c) { a = new i64[1]; }
    return a[0];
}
";
    let both_branches = "fn both(n : i64, c : bool) : i64 {
    var a : i64[] = new i64[n];
    if (c) { a = new i64[1]; } else { a = new i64[2]; }
    return a[0];
}
";
    assert_eq!(array_releases_in("one", one_branch), 2);
    assert_eq!(array_releases_in("both", both_branches), 3);
}

/// One exit hands the buffer to a callee that stores it, the other keeps it. The
/// giving exit's release is guarded by a departure flag, so it runs only while the
/// buffer is still held: both functions hold the same two release statements.
#[test]
fn test_owner_given_away_on_one_return_keeps_its_release_behind_a_departure_flag() {
    let given_away = "class Box { pub(file) held : i64[]; Box() { self.held = new i64[1]; } }
fn keepIt(own b : i64[], mut bx : Box) : void { bx.held = b; }
fn giveOne(n : i64, c : bool, mut bx : Box) : i64 {
    var a : i64[] = new i64[n];
    if (c) { keepIt(own a, mut bx); return 1; }
    return a[0];
}
";
    let kept = "fn keepOne(n : i64, c : bool) : i64 {
    var a : i64[] = new i64[n];
    let pa : i64[] = a;
    if (c) { return a[0]; }
    return a[0];
}
";
    assert_eq!(array_releases_in("giveOne", given_away), 2);
    assert_eq!(array_releases_in("keepOne", kept), 2);
}

/// A fresh buffer built into a struct literal leaves with the literal: the literal's
/// own teardown (`StackDtor`) releases it and the function holds no `FreeArray`. A
/// buffer first bound to a name releases through that name's own `FreeArray`.
#[test]
fn test_buffer_stored_into_a_struct_literal_is_released_through_the_literal() {
    let fresh = "fn lit(n : i64) : i64 {
    let p = Pack { xs: new i64[n], n: 1 };
    return p.n;
}
";
    let named = "fn litNamed(n : i64) : i64 {
    var a : i64[] = new i64[n];
    let p = Pack { xs: a, n: 1 };
    return p.n;
}
";
    let program: HirProgram =
        tests::analyze_code_uninlined(&format!("{SINK}{PACK}{fresh}{named}{MAIN}"));
    let teardowns = |function: &str| {
        tests::count_stmts(&program, function, |kind| {
            matches!(kind, HirStmtKind::StackDtor { .. })
        })
    };
    assert_eq!(teardowns("lit"), 1);
    assert_eq!(array_releases_in("lit", fresh), 0);
    assert_eq!(array_releases_in("litNamed", named), 1);
}

/// An alias of the owner that dies in its inner block leaves the owner to its own
/// scope end: the alias releases nothing.
#[test]
fn test_alias_that_dies_in_an_inner_block_leaves_the_owner_to_its_scope() {
    let with_alias = "fn aliasDied(n : i64) : i64 {
    var a : i64[] = new i64[n];
    let pa : i64[] = a;
    var b : i64[] = new i64[n];
    let pb : i64[] = b;
    {
        let c : i64[] = a;
        c[0] = 1;
    }
    return b[0];
}
";
    assert_eq!(array_releases_in("aliasDied", with_alias), 2);
}

/// The same owner read after the inner block is still released once by its own
/// scope, so the alias inside the block adds nothing.
#[test]
fn test_alias_read_after_its_block_does_not_add_a_release() {
    let alias_read_later = "fn aliasLater(n : i64) : i64 {
    var a : i64[] = new i64[n];
    var c : i64[] = a;
    c[0] = 1;
    return a[0];
}
";
    assert_eq!(array_releases_in("aliasLater", alias_read_later), 1);
}
