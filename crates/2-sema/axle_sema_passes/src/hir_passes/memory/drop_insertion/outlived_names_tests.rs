//! A value picked by a branch, or handed back by a call, is the storage of the
//! name it came from: a holder that outlives that name keeps it from releasing
//! what the holder still reads.
//!
//! Each program is read off the real front end. `t` is made in a block that ends
//! before the holder does, and the test counts the releases of `t`.

use axle_hir_core::ids::LocalId;
use axle_hir_core::naming;

use axle_hir::expr::HirExprKind;
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_stmt, HirVisit};

use super::test_support::flagged_names;
use crate::tests;

const DECLARATIONS: &str = "class Tag {
    pub v : i32;
    pub items : i32[];
    Tag(v : i32) { self.v = v; self.items = new i32[4]; }
    pub fn me(self) : Tag { return self; }
}
class Slot { pub tag : Tag | null; Slot() { self.tag = null; } }
class Box { pub tag : Tag; Box(own tag : Tag) { self.tag = tag; } }
enum Maybe { None, Some(Tag) }
fn make(v : i32) : Tag { return new Tag(v); }
fn pick(a : Tag, b : Tag, first : bool) : Tag {
    if (first) { return a.me(); }
    return b.me();
}
fn keep(own t : Tag, mut into : Slot) : void { into.tag = t; }
fn look(t : Tag) : i32 { return t.v; }
";

/// The releases of one local, an object or an array, wherever they stand.
struct ReleasesOf {
    local: LocalId,
    found: usize,
}

impl HirVisit for ReleasesOf {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::DropOwnedObject { ptr, .. } | HirStmtKind::FreeArray { ptr, .. } =
            &stmt.kind
        {
            let releases_it = matches!(ptr.kind, HirExprKind::Local(id) if id == self.local);
            self.found += usize::from(releases_it);
        }
        walk_hir_stmt(self, stmt);
    }
}

/// `true` when `t` has one release, run only on the paths that keep it: the drop flag
/// its door sets skips it on the others.
fn t_is_released_where_kept(body: &str) -> bool {
    let program = tests::analyze_code_uninlined(&format!(
        "{DECLARATIONS}fn scenario(yes : bool) : i32 {{ {body} }}\n"
    ));
    let flagged = flagged_names(tests::user_fn(&program, "scenario"));
    flagged.iter().any(|name| name == "t") && releases_of_t(body) == 1
}

/// How many releases a function whose body is `body` gives the locals `is_it`
/// picks by name.
fn releases_of(body: &str, is_it: impl Fn(&str) -> bool) -> usize {
    let program = tests::analyze_code_uninlined(&format!(
        "{DECLARATIONS}fn scenario(yes : bool) : i32 {{ {body} }}\n"
    ));
    let scenario = tests::user_fn(&program, "scenario");
    let picked = scenario.locals.iter().filter(|local| is_it(&local.name));
    let releases = picked.map(|local| {
        let mut releases = ReleasesOf {
            local: local.id,
            found: 0,
        };
        releases.visit_block(&scenario.body);
        releases.found
    });
    releases.sum()
}

fn releases_of_t(body: &str) -> usize {
    releases_of(body, |name| name == "t")
}

/// The releases of a name two branches fill: one ahead of each store, one at the exit.
const EACH_STORE_AND_THE_EXIT: usize = 3;

fn releases_of_t_or_u(body: &str) -> usize {
    releases_of(body, |name| name == "t" || name == "u")
}

/// The control: nothing outlives `t`, so its block releases it.
#[test]
fn test_outlived_name_a_value_only_looked_at_is_released() {
    let looked_at = releases_of_t("{ let t = make(1); look(t); } return 0;");
    assert_eq!(looked_at, 1);
}

#[test]
fn test_outlived_name_a_choice_stored_in_an_outer_name_keeps_it() {
    let stored =
        releases_of_t("var o = make(0); { let t = make(1); o = yes ? t : make(2); } return o.v;");
    assert_eq!(stored, 0);
}

#[test]
fn test_outlived_name_one_of_two_arguments_stored_in_an_outer_name_keeps_it() {
    let stored = releases_of_t(
        "var o = make(0); { let t = make(1); let u = make(2); o = pick(t, u, yes); } return o.v;",
    );
    assert_eq!(stored, 0);
}

/// `o` holds nothing before the store, so the move leaves no storage behind.
#[test]
fn test_outlived_name_a_store_over_null_keeps_it() {
    let stored = releases_of_t(
        "var o : Tag | null = null; { let t = make(1); o = t; }
         if (o == null) { return 0; } return o.v;",
    );
    assert_eq!(stored, 0);
}

/// Each branch names its object, and the names of one are over in the other: the outer name
/// is the one owner left, so its block releases it. A release also stands ahead of each store.
#[test]
fn test_outlived_name_filled_from_a_name_of_each_branch_releases_the_object() {
    let bodies = [
        "var o : Tag; if (yes) { let t = make(1); o = t; } else { let u = make(2); o = u; } return o.v;",
        "var o : Tag; if (yes) { let t = make(1); let v = t; o = v; } else { let u = make(2); o = u; } return o.v;",
    ];
    for body in bodies {
        assert_eq!(
            releases_of(body, |name| name == "o"),
            EACH_STORE_AND_THE_EXIT,
            "{body}"
        );
        assert_eq!(releases_of_t_or_u(body), 0, "{body}");
    }
}

/// The first branch stores a new object over nothing, which has nothing to release.
#[test]
fn test_outlived_name_filled_from_a_name_of_one_branch_releases_the_object() {
    const THE_NAMED_STORE_AND_THE_EXIT: usize = 2;
    let body =
        "var o : Tag; if (yes) { o = make(1); } else { let u = make(2); o = u; } return o.v;";
    let released = releases_of(body, |name| name == "o");
    assert_eq!(released, THE_NAMED_STORE_AND_THE_EXIT);
    assert_eq!(releases_of_t_or_u(body), 0);
}

/// `kept` still reads the object of the first branch when the second one stores its own.
#[test]
fn test_outlived_name_filled_from_a_branch_another_name_reads_is_not_released_twice() {
    let body = "var kept = make(0); var o = make(3);
        if (yes) { let t = make(1); o = t; kept = t; } else { let u = make(2); o = u; }
        return o.v + kept.v;";
    assert_eq!(releases_of_t_or_u(body), 0);
}

/// Both live in one block: the name that made the value still releases it.
#[test]
fn test_outlived_name_a_choice_read_in_the_same_block_is_released() {
    let read = releases_of_t("let t = make(1); let v = look(yes ? t : t); return v;");
    assert_eq!(read, 1);
}

#[test]
fn test_outlived_name_a_value_handed_back_into_a_field_leaves() {
    let stored = releases_of_t(
        "let s = new Slot(); { let t = make(1); s.tag = t.me(); }
         let held = s.tag; if (held == null) { return 0; } return held.v;",
    );
    assert_eq!(stored, 0);
}

#[test]
fn test_outlived_name_a_choice_put_in_an_array_slot_leaves_on_its_branch() {
    assert!(t_is_released_where_kept(
        "var row : Tag[] = [make(0)]; { let t = make(1); row[0] = yes ? t : make(2); }
         return row[0].v;",
    ));
}

#[test]
fn test_outlived_name_a_value_handed_back_into_an_enum_leaves() {
    let stored = releases_of_t(
        "var m = Maybe::None; { let t = make(1); m = Maybe::Some(t.me()); }
         return match m { Maybe::Some(held) => held.v, Maybe::None => 0, };",
    );
    assert_eq!(stored, 0);
}

#[test]
fn test_outlived_name_a_choice_given_to_a_callee_leaves() {
    let given = releases_of_t(
        "var s = new Slot(); { let t = make(1); keep(yes ? t : make(2), mut s); }
         let held = s.tag; if (held == null) { return 0; } return held.v;",
    );
    assert_eq!(given, 0);
}

/// `b` is assigned twice, so nothing tears its object down: `t` stays the owner
/// only while its block lasts as long as `b`.
#[test]
fn test_outlived_name_a_value_held_by_an_object_of_an_outer_name_leaves() {
    let held = releases_of_t(
        "var b = new Box(make(0)); { let t = make(1); b = new Box(t.me()); } return b.tag.v;",
    );
    assert_eq!(held, 0);
}

// ── Twisted forms ────────────────────────────────────────────────────

/// Each way to pick a value, over a `t` whose block ends before `o`'s.
#[test]
fn test_outlived_name_every_way_to_pick_keeps_it() {
    let picks = [
        "yes ? (yes ? make(2) : t) : make(3)",
        "match 4 { 4 => t, _ => make(2), }",
        "yes ? t.me() : make(2)",
        "pick(yes ? t : make(2), make(3), yes)",
        "pick(pick(make(2), t, yes), make(3), yes)",
        "pick(t.me().me(), make(3), yes)",
    ];
    for pick in picks {
        let body = format!("var o = make(0); {{ let t = make(1); o = {pick}; }} return o.v;");
        assert_eq!(releases_of_t(&body), 0, "{pick}");
    }
}

/// `spare ?? t`: the fallback is the storage of `t`.
#[test]
fn test_outlived_name_a_fallback_keeps_it() {
    let stored = releases_of_t(
        "let spare : Tag | null = null; var o = make(0);
         { let t = make(1); o = spare ?? t; } return o.v;",
    );
    assert_eq!(stored, 0);
}

/// Two blocks deep, and the store under a branch.
#[test]
fn test_outlived_name_a_store_under_a_branch_two_blocks_down_keeps_it() {
    let stored = releases_of_t(
        "var o = make(0); { let t = make(1); if (yes) { { o = yes ? t : make(2); } } } return o.v;",
    );
    assert_eq!(stored, 0);
}

/// `o` reads the `t` of the last turn once the loop has ended.
#[test]
fn test_outlived_name_a_choice_stored_on_each_turn_keeps_it() {
    let stored = releases_of_t(
        "var o = make(0); for i of 0..3 { let t = make(i); o = yes ? t : make(2); } return o.v;",
    );
    assert_eq!(stored, 0);
}

/// A part of `t` is as much its storage as the whole.
#[test]
fn test_outlived_name_a_choice_of_its_field_keeps_it() {
    let stored = releases_of_t(
        "var o = new i32[4]; { let t = make(1); o = yes ? t.items : new i32[4]; } return o[0];",
    );
    assert_eq!(stored, 0);
}

/// A number read out of `t` is a copy: nothing outlives `t`.
#[test]
fn test_outlived_name_a_choice_of_its_number_is_released() {
    let read = releases_of_t("var n = 0; { let t = make(1); n = yes ? t.v : look(t); } return n;");
    assert_eq!(read, 1);
}

/// The value is a new object made by reading `t`, not `t`.
#[test]
fn test_outlived_name_an_object_made_from_it_is_released() {
    let made = releases_of_t(
        "var o = make(0); { let t = make(1); o = yes ? make(look(t)) : make(2); } return o.v;",
    );
    assert_eq!(made, 1);
}

/// `o` ends with `t`: whoever is picked, `t` releases its own object.
#[test]
fn test_outlived_name_a_holder_of_the_same_block_takes_nothing() {
    let picked = releases_of_t(
        "{ var o = make(0); let t = make(1); o = yes ? t : make(2); look(o); } return 0;",
    );
    assert_eq!(picked, 1);
}

/// A field releases what it holds, so a value stored there leaves even when the
/// object lives in the block of `t`.
#[test]
fn test_outlived_name_a_choice_stored_in_a_field_of_the_same_block_leaves_on_its_branch() {
    assert!(t_is_released_where_kept(
        "let s = new Slot(); let t = make(1); s.tag = yes ? t : make(2); return 0;",
    ));
}

/// An object nobody tears down, in the block of `t`: `t` stays the owner.
#[test]
fn test_outlived_name_a_value_held_by_an_object_of_the_same_block_is_released() {
    let held = releases_of_t(
        "var b = new Box(make(0)); let t = make(1); b = new Box(t.me()); return b.tag.v;",
    );
    assert_eq!(held, 1);
}

/// The storage of `t` reached through other names, each declared from the one
/// before: a holder of the last is a holder of `t`.
#[test]
fn test_outlived_name_a_store_of_a_name_read_from_it_keeps_it() {
    let chains = [
        "let u = yes ? t : make(2); o = u;",
        "let u = yes ? t : make(2); let w = u; o = w;",
        "let u = pick(t, make(2), yes); o = u;",
        "let u = yes ? t : make(2); o = pick(u, make(3), yes);",
        "let u = yes ? t : make(2); o = yes ? u : make(3);",
        "let u = yes ? t : make(2); { let w = u.me(); { o = w; } }",
        "var u = make(4); u = yes ? t : make(2); o = u;",
        "var u = make(4); if (yes) { u = t; } o = u;",
    ];
    for chain in chains {
        let body = format!("var o = make(0); {{ let t = make(1); {chain} }} return o.v;");
        assert_eq!(releases_of_t(&body), 0, "{chain}");
    }
}

/// A name bound again reads its new object, and what it held before is no
/// concern of whoever takes the new one.
#[test]
fn test_outlived_name_a_name_bound_again_forgets_it() {
    let stored = releases_of_t(
        "var o = make(0);
         { let t = make(1); var u = yes ? t : make(2); u = make(3); o = u; } return o.v;",
    );
    assert_eq!(stored, 1);
}

/// A store the expression around it may skip leaves `u` as it was on the path
/// that skipped it.
#[test]
fn test_outlived_name_a_store_that_may_be_skipped_does_not_forget_it() {
    let skipped = [
        "if (yes) { u = make(3); } o = u;",
        "if (yes && (u = make(3)).v > 0) { o = make(9); } o = u;",
        "for i of 0..2 { u = make(i); } o = u;",
    ];
    for store in skipped {
        let body = format!(
            "var o = make(0); {{ let t = make(1); var u = yes ? t : make(2); {store} }} return o.v;"
        );
        assert_eq!(releases_of_t(&body), 0, "{store}");
    }
}

/// `w` was read from `u` while `u` held `t`: binding `u` again changes nothing
/// about `w`.
#[test]
fn test_outlived_name_a_second_name_remembers_it_past_a_new_binding() {
    let stored = releases_of_t(
        "var o = make(0);
         { let t = make(1); var u = yes ? t : make(2); let w = u; u = make(3); o = w; }
         return o.v;",
    );
    assert_eq!(stored, 0);
}

/// `t.items` in a local, then in an outer one.
#[test]
fn test_outlived_name_its_field_read_through_a_local_keeps_it() {
    let stored = releases_of_t(
        "var o = new i32[4]; { let t = make(1); let u = t.items; o = u; } return o[0];",
    );
    assert_eq!(stored, 0);
}

/// The arm names the object it makes, and yields that object: the name owes
/// nothing.
#[test]
fn test_outlived_name_a_temporary_an_arm_hands_back_is_not_released_there() {
    let handed_back = releases_of(
        "let o = yes ? make(1).me() : make(2); return o.v;",
        |name| name.starts_with(naming::OWN_TEMP_PREFIX),
    );
    assert_eq!(handed_back, 0);
}

/// An array literal's block ends in a name of its own, which is no loan: the
/// buffer a branch or a turn displaces is released.
#[test]
fn test_outlived_name_an_array_rebuilt_on_one_path_keeps_its_release() {
    let rebuilt = [
        "if (yes) { a = [make(1), make(2)]; }",
        "for i of 0..2 { a = [make(i)]; }",
        "for i of 0..2 { let k = make(i); a = [k, make(1)]; }",
        "while (a.length < 2) { a = [make(1), make(2)]; }",
    ];
    for store in rebuilt {
        let body = format!("var a : Tag[] = [make(0)]; {store} return a[0].v;");
        assert_eq!(releases_of(&body, |name| name == "a"), 1, "{store}");
    }
}
