use axle_hir_core::verdict::CallerElements;

use axle_hir::program::HirProgram;

use crate::tests::{self, FreeArrays};

/// The element class every fixture shares.
const ITEM: &str = "class Item {
    pub v : i32;
    Item(v : i32) { self.v = v; }
    drop() { self.v = 0; }
}
";

/// The callee every fixture asks about.
const TOTAL: &str = "@inline(never)
fn total(own items : Item[]) : i32 {
    return items[0].v;
}
";

fn caller_elements(program: &HirProgram, name: &str) -> CallerElements {
    tests::user_fn(program, name).params[0].caller_elements
}

/// How many `FreeArray` releases of `name` walk their slots.
fn slot_walks(program: &HirProgram, name: &str) -> usize {
    FreeArrays::of(program, name).walking
}

#[test]
fn test_unique_array_params_sole_owner_caller_stamps_and_walks_the_slots() {
    let program = tests::analyze_code_uninlined(&format!(
        "{ITEM}{TOTAL}fn main() : i32 {{
    var items : Item[] = new Item[1];
    items[0] = new Item(3);
    return total(own items) - 3;
}}
"
    ));
    assert_eq!(
        caller_elements(&program, "total"),
        CallerElements::SolelyOwned
    );
    assert_eq!(slot_walks(&program, "total"), 1);
}

#[test]
fn test_unique_array_params_caller_keeping_an_element_name_refuses_the_slot() {
    let program = tests::analyze_code_uninlined(&format!(
        "{ITEM}{TOTAL}fn main() : i32 {{
    var items : Item[] = new Item[1];
    items[0] = new Item(3);
    let kept : Item = items[0];
    return total(own items) - kept.v;
}}
"
    ));
    assert_eq!(caller_elements(&program, "total"), CallerElements::Unproven);
    assert_eq!(slot_walks(&program, "total"), 0);
}

#[test]
fn test_unique_array_params_one_unproven_caller_refuses_every_caller() {
    let program = tests::analyze_code_uninlined(&format!(
        "{ITEM}{TOTAL}@inline(never)
fn fresh() : i32 {{
    var items : Item[] = new Item[1];
    items[0] = new Item(1);
    return total(own items);
}}
fn main() : i32 {{
    var items : Item[] = new Item[1];
    items[0] = new Item(3);
    let kept : Item = items[0];
    return total(own items) + fresh() - kept.v - 1;
}}
"
    ));
    assert_eq!(caller_elements(&program, "total"), CallerElements::Unproven);
}

#[test]
fn test_unique_array_params_forwarded_parameter_is_proven_through_the_relay() {
    let program = tests::analyze_code_uninlined(&format!(
        "{ITEM}{TOTAL}@inline(never)
fn relay(own items : Item[]) : i32 {{
    return total(own items);
}}
fn main() : i32 {{
    var items : Item[] = new Item[1];
    items[0] = new Item(3);
    return relay(own items) - 3;
}}
"
    ));
    assert_eq!(
        caller_elements(&program, "relay"),
        CallerElements::SolelyOwned
    );
    assert_eq!(
        caller_elements(&program, "total"),
        CallerElements::SolelyOwned
    );
    assert_eq!(slot_walks(&program, "relay"), 0);
    assert_eq!(slot_walks(&program, "total"), 1);
}

/// No run fills the parameter, and a refusal would spread to what the body gives it to.
#[test]
fn test_unique_array_params_uncalled_function_is_proven() {
    let program = tests::analyze_code_uninlined(&format!(
        "{ITEM}{TOTAL}fn main() : i32 {{
    return 0;
}}
"
    ));
    assert_eq!(
        caller_elements(&program, "total"),
        CallerElements::SolelyOwned
    );
}
