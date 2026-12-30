//! What a store in an arm of a `match` releases, held against the same choice written with
//! `if` / `else`.

use axle_hir::stmt::HirStmtKind;

use crate::tests;

const PRELUDE: &str = "class Node { pub v : i32; Node(v : i32) { self.v = v; } drop() { } }
fn made(v : i32) : Node { return new Node(v); }
";

/// How many objects `job` releases, over all its paths.
fn releases(body: &str) -> usize {
    let source = format!(
        "{PRELUDE}fn job(c : i32) : i32 {{ {body} }}\nfn main() : i32 {{ return job(1); }}"
    );
    let program = tests::analyze_code_uninlined(&source);
    tests::count_stmts(&program, "job", |kind| {
        matches!(
            kind,
            HirStmtKind::Free(_) | HirStmtKind::DropOwnedObject { .. }
        )
    })
}

/// The two spellings of one choice release alike, and release something.
fn assert_released_alike(as_match: &str, as_if: &str) {
    let expected = releases(as_if);
    assert!(expected > 0, "{as_if}");
    assert_eq!(releases(as_match), expected, "{as_match}");
}

#[test]
fn test_match_arm_a_store_releases_what_the_variable_held() {
    assert_released_alike(
        "var n = made(9); match c { 1 => { n = made(1); }, _ => { n = made(2); }, } return n.v;",
        "var n = made(9); if (c == 1) { n = made(1); } else { n = made(2); } return n.v;",
    );
}

#[test]
fn test_match_arm_an_arm_without_a_block_stores_like_a_block() {
    assert_released_alike(
        "var n = made(9); match c { 1 => n = made(1), _ => n = made(2), } return n.v;",
        "var n = made(9); if (c == 1) { n = made(1); } else { n = made(2); } return n.v;",
    );
}

#[test]
fn test_match_arm_a_named_object_passes_its_release_to_the_variable() {
    assert_released_alike(
        "var n = made(9); match c { 1 => { let a = made(1); n = a; }, _ => { let b = made(2); n = b; }, } return n.v;",
        "var n = made(9); if (c == 1) { let a = made(1); n = a; } else { let b = made(2); n = b; } return n.v;",
    );
}

#[test]
fn test_match_arm_a_variable_without_a_value_is_filled_by_the_arms() {
    assert_released_alike(
        "var n : Node; match c { 1 => { let a = made(1); n = a; }, _ => { let b = made(2); n = b; }, } return n.v;",
        "var n : Node; if (c == 1) { let a = made(1); n = a; } else { let b = made(2); n = b; } return n.v;",
    );
}

#[test]
fn test_match_arm_an_arm_that_leaves_the_loop_keeps_its_own_path() {
    assert_released_alike(
        "var n = made(9); for i of 0..3 { match c { 1 => { n = made(1); }, 2 => { break; }, _ => { n = made(2); }, } } return n.v;",
        "var n = made(9); for i of 0..3 { if (c == 1) { n = made(1); } else if (c == 2) { break; } else { n = made(2); } } return n.v;",
    );
}

/// `k` still reads the first object where the store displaces it, so `k` releases it.
#[test]
fn test_match_arm_an_object_another_name_reads_is_released_by_that_name() {
    assert_released_alike(
        "var n = made(9); let k = n; match c { 1 => { n = made(1); }, _ => { n = made(2); }, } return n.v + k.v;",
        "var n = made(9); let k = n; if (c == 1) { n = made(1); } else { n = made(2); } return n.v + k.v;",
    );
}

/// Arms of a `match` inside an arm are statement blocks as well.
#[test]
fn test_match_arm_a_named_object_two_choices_deep_passes_its_release() {
    assert_released_alike(
        "var n = made(9); match c { 1 => match c + 1 { 2 => { let a = made(1); n = a; }, _ => { let d = made(4); n = d; }, }, _ => { let b = made(2); n = b; }, } return n.v;",
        "var n = made(9); if (c == 1) { if (c + 1 == 2) { let a = made(1); n = a; } else { let d = made(4); n = d; } } else { let b = made(2); n = b; } return n.v;",
    );
}

/// The value of the `match` is read, so its arms are no paths of the graph. A store there
/// that would displace the object `k` reads releases nothing itself: each name does, at
/// the end.
#[test]
fn test_match_arm_a_store_inside_a_value_that_is_read_leaves_the_release_to_the_names() {
    let of_one_name = releases("let k = made(9); return k.v;");
    let read = releases(
        "var n = made(9); let k = n; let r = match c { 1 => { let old = k.v; 4; }, _ => 5, }; return n.v + k.v + r;",
    );
    assert_eq!(read, of_one_name);
}
