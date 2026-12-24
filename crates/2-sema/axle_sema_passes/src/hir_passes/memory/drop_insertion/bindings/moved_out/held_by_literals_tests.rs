//! A struct that leaves takes the names its literals carried, and one that
//! stays takes none.

use super::support::moved_locals_of;
use crate::tests;

/// The struct every case builds, and the places and callees it can leave for.
const HOLDERS: &str = "class Node { pub v : i32; constructor(v : i32) { self.v = v; } }
struct Pack { pub xs : i32[]; pub weight : i32; }
struct Crate { pub pack : Pack; }
struct Handles { pub node : Shared<Node>; }
class Shelf {
    pub kept : Pack;
    pub handles : Handles;
    constructor() {
        self.kept = Pack { xs: new i32[1], weight: 0 };
        self.handles = Handles { node: share new Node(0) };
    }
}
fn eat(own p : Pack) : i32 { return p.xs[0]; }
fn unpack(own c : Crate) : i32 { return c.pack.xs[0]; }
fn look(p : Pack) : i32 { return p.xs[0]; }
fn make(n : i32) : Pack { return Pack { xs: new i32[n], weight: n }; }
fn wrap(xs : i32[]) : Pack { return Pack { xs: xs, weight: 1 }; }
";

/// The names `body` gives away, in the function's own order, and whether the
/// planner may flag any of them.
fn given_away(body: &str) -> (Vec<String>, bool) {
    // A `mut` parameter nothing writes through is refused.
    let shelf = match body.contains("shelf.") {
        true => "mut shelf : Shelf, ",
        false => "",
    };
    let program = tests::analyze_code_uninlined(&format!(
        "{HOLDERS}fn caller({shelf}yes : bool) : i32 {{ {body} }}\n"
    ));
    let caller = program
        .functions
        .iter()
        .find(|f| f.name == "caller")
        .expect("the fixture declares `caller`");
    let moved = moved_locals_of(&program, caller);
    let names = caller
        .locals
        .iter()
        .filter(|local| moved.all.contains(&local.id))
        .map(|local| local.name.clone())
        .collect();
    let xs_is_flaggable = caller
        .locals
        .iter()
        .any(|local| local.name == "xs" && moved.flaggable.contains(&local.id));
    (names, xs_is_flaggable)
}

fn assert_xs_leaves(body: &str) {
    let (names, flaggable) = given_away(body);
    assert!(names.contains(&"xs".to_string()), "{names:?}");
    assert!(!flaggable, "no door names `xs`, so no flag can follow it");
}

fn assert_xs_stays(body: &str) {
    let (names, _) = given_away(body);
    assert!(!names.contains(&"xs".to_string()), "{names:?}");
}

#[test]
fn test_collect_moved_out_a_struct_stored_in_a_field_takes_what_it_holds() {
    assert_xs_leaves(
        "let xs = new i32[4];
         let p = Pack { xs: xs, weight: 1 };
         shelf.kept = own p;
         return 0;",
    );
}

#[test]
fn test_collect_moved_out_a_literal_stored_in_a_field_takes_what_it_holds() {
    assert_xs_leaves(
        "let xs = new i32[4];
         shelf.kept = Pack { xs: xs, weight: 1 };
         return 0;",
    );
}

#[test]
fn test_collect_moved_out_a_struct_given_to_a_callee_takes_what_it_holds() {
    assert_xs_leaves(
        "let xs = new i32[4];
         let p = Pack { xs: xs, weight: 1 };
         return eat(own p);",
    );
}

#[test]
fn test_collect_moved_out_a_struct_stored_on_one_path_takes_what_it_holds() {
    assert_xs_leaves(
        "let xs = new i32[4];
         let p = Pack { xs: xs, weight: 1 };
         if (yes) { shelf.kept = own p; }
         return 0;",
    );
}

#[test]
fn test_collect_moved_out_a_struct_held_by_the_one_that_leaves_goes_along() {
    assert_xs_leaves(
        "let xs = new i32[4];
         let crated = Crate { pack: Pack { xs: xs, weight: 1 } };
         return unpack(own crated);",
    );
}

#[test]
fn test_collect_moved_out_a_literal_chosen_by_a_ternary_takes_what_it_holds() {
    assert_xs_leaves(
        "let xs = new i32[4];
         shelf.kept = yes
             ? Pack { xs: xs, weight: 1 }
             : Pack { xs: new i32[2], weight: 2 };
         return 0;",
    );
}

#[test]
fn test_collect_moved_out_a_struct_that_stays_takes_nothing() {
    assert_xs_stays(
        "let xs = new i32[4];
         let p = Pack { xs: xs, weight: 1 };
         return look(p) + p.weight;",
    );
}

#[test]
fn test_collect_moved_out_a_struct_lent_to_a_callee_takes_nothing() {
    assert_xs_stays(
        "let xs = new i32[4];
         let p = Pack { xs: xs, weight: 1 };
         return look(p);",
    );
}

/// The field raises a count of its own; the name still owes the one it had.
#[test]
fn test_collect_moved_out_a_counted_handle_in_a_struct_that_leaves_stays() {
    let (names, _) = given_away(
        "let node : Shared<Node> = share new Node(1);
         let h = Handles { node: node };
         shelf.handles = own h;
         return 0;",
    );
    assert!(!names.contains(&"node".to_string()), "{names:?}");
}

#[test]
fn test_collect_moved_out_a_struct_given_another_value_takes_nothing() {
    assert_xs_stays(
        "let xs = new i32[4];
         var p = Pack { xs: xs, weight: 1 };
         p = make(2);
         return eat(own p);",
    );
}

#[test]
fn test_collect_moved_out_a_struct_replaced_on_one_path_takes_what_it_held() {
    assert_xs_leaves(
        "let xs = new i32[4];
         var p = Pack { xs: xs, weight: 1 };
         if (yes) { p = make(2); }
         return eat(own p);",
    );
}

#[test]
fn test_collect_moved_out_a_struct_replaced_after_it_left_takes_what_it_held() {
    assert_xs_leaves(
        "let xs = new i32[4];
         var p = Pack { xs: xs, weight: 1 };
         let first = eat(own p);
         p = make(2);
         return first + eat(own p);",
    );
}

/// The value `p` is given may hold `xs` again.
#[test]
fn test_collect_moved_out_a_struct_replaced_by_one_built_on_the_name_takes_it() {
    assert_xs_leaves(
        "let xs = new i32[4];
         var p = Pack { xs: xs, weight: 1 };
         p = wrap(xs);
         return eat(own p);",
    );
}

#[test]
fn test_collect_moved_out_a_struct_replaced_by_one_built_on_its_field_takes_what_it_held() {
    assert_xs_leaves(
        "let xs = new i32[4];
         var p = Pack { xs: xs, weight: 1 };
         p = wrap(p.xs);
         return eat(own p);",
    );
}

#[test]
fn test_collect_moved_out_a_struct_replaced_in_a_loop_takes_what_it_held() {
    assert_xs_leaves(
        "let xs = new i32[4];
         var p = Pack { xs: xs, weight: 1 };
         for (turn of 0..2) { p = make(turn); }
         return eat(own p);",
    );
}
