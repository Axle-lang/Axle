//! `own found`, `found` a `T | null` local checked against `null`: the operand
//! arrives as a cast over the name, and the name leaves all the same.

use super::support::moved_out_of;
use crate::hir_passes::memory::drop_insertion::test_support::flagged_names;
use crate::tests;

/// The classes and callees every case gives its object to.
const RECEIVERS: &str = "class Box { pub data : i32[]; constructor() { self.data = new i32[4]; } }
class Holder {
    pub box : Box;
    pub n : i32;
    constructor(own box : Box, n : i32) {
        if (n > 0) { self.box = box; self.n = n; } else { self.box = box; self.n = 0; }
    }
}
enum Slot { Empty, Full(Box) }
class Shelf {
    pub(file) box : Box | null;
    constructor() {}
}
fn make(yes : bool) : Box | null { if (!yes) { return null; } return new Box(); }
fn eat(own box : Box) : i32 { return box.data[0]; }
fn look(box : Box) : i32 { return box.data[0]; }
";

/// The locals `caller` gives away, by name, in the function's own order.
fn given_away(body: &str) -> Vec<String> {
    let program = tests::analyze_code_uninlined(&format!(
        "{RECEIVERS}fn caller(yes : bool) : i32 {{ {body} }}\n"
    ));
    let caller = program
        .functions
        .iter()
        .find(|f| f.name == "caller")
        .expect("the fixture declares `caller`");
    let moved = moved_out_of(&program, caller);
    caller
        .locals
        .iter()
        .filter(|local| moved.contains(&local.id))
        .map(|local| local.name.clone())
        .collect()
}

/// The locals of `caller` the pass released behind a flag.
fn flagged(body: &str) -> Vec<String> {
    let program = tests::analyze_code_uninlined(&format!(
        "{RECEIVERS}fn caller(yes : bool) : i32 {{ {body} }}\n"
    ));
    let caller = program
        .functions
        .iter()
        .find(|f| f.name == "caller")
        .expect("the fixture declares `caller`");
    flagged_names(caller)
}

#[test]
fn test_collect_moved_out_a_narrowed_name_given_to_a_constructor_leaves() {
    let given = given_away(
        "let found : Box | null = make(yes);
         if (found == null) { return 0; }
         let holder : Holder = new Holder(own found, 1);
         return holder.box.data[0];",
    );
    assert_eq!(given, vec!["found".to_string()]);
}

#[test]
fn test_collect_moved_out_a_narrowed_name_given_to_a_function_leaves() {
    let given = given_away(
        "let found : Box | null = make(yes);
         if (found == null) { return 0; }
         return eat(own found);",
    );
    assert_eq!(given, vec!["found".to_string()]);
}

#[test]
fn test_collect_moved_out_a_narrowed_name_put_in_an_enum_leaves() {
    let given = given_away(
        "let found : Box | null = make(yes);
         if (found == null) { return 0; }
         let slot : Slot = Slot::Full(found);
         return match (slot) { Slot::Full(b) => b.data[0], Slot::Empty => 0 };",
    );
    assert!(given.contains(&"found".to_string()), "{given:?}");
}

#[test]
fn test_collect_moved_out_a_narrowed_name_stored_into_a_field_leaves() {
    let given = given_away(
        "let found : Box | null = make(yes);
         if (found == null) { return 0; }
         var shelf : Shelf = new Shelf();
         shelf.box = found;
         return 1;",
    );
    assert!(given.contains(&"found".to_string()), "{given:?}");
}

/// Lending the narrowed name leaves it with its release.
#[test]
fn test_collect_moved_out_a_narrowed_name_only_read_stays() {
    let given = given_away(
        "let found : Box | null = make(yes);
         if (found == null) { return 0; }
         return look(found) + found.data[0];",
    );
    assert!(given.is_empty(), "{given:?}");
}

/// A name that was never nullable reaches the constructor with no cast.
#[test]
fn test_collect_moved_out_a_plain_name_given_to_a_constructor_leaves() {
    let given = given_away(
        "let found : Box = new Box();
         let holder : Holder = new Holder(own found, 1);
         return holder.box.data[0];",
    );
    assert_eq!(given, vec!["found".to_string()]);
}

/// Given on one path only, the name keeps its release on the other: the door
/// table reads the same name as the collector, so a flag tells the two apart.
#[test]
fn test_collect_moved_out_a_narrowed_name_given_on_one_path_is_flagged() {
    let names = flagged(
        "let found : Box | null = make(yes);
         if (found == null) { return 0; }
         if (yes) { let holder : Holder = new Holder(own found, 1); return holder.box.data[0]; }
         return 5;",
    );
    assert_eq!(names, vec!["found".to_string()]);
}

#[test]
fn test_collect_moved_out_a_narrowed_name_given_to_a_function_on_one_path_is_flagged() {
    let names = flagged(
        "let found : Box | null = make(yes);
         if (found == null) { return 0; }
         if (yes) { return eat(own found); }
         return 5;",
    );
    assert_eq!(names, vec!["found".to_string()]);
}
