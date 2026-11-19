use axle_hir::visitor::{walk_hir_stmt, HirVisit};
use axle_hir::{ArrayElementCleanup, CallerElements, HirProgram, HirStmt, HirStmtKind};

use crate::tests;

/// The element class every fixture shares.
const ITEM: &str = "class Item {
    pub v : i32;
    constructor(v : i32) { self.v = v; }
    drop() { self.v = 0; }
}
";

/// The callee every fixture asks about.
const TOTAL: &str = "@inline(never)
fn total(own items : Item[]) : i32 {
    return items[0].v;
}
";

fn function<'p>(program: &'p HirProgram, name: &str) -> &'p axle_hir::HirFunction {
    program
        .functions
        .iter()
        .find(|f| f.name == name)
        .expect("the fixture declares the function")
}

fn caller_elements(program: &HirProgram, name: &str) -> CallerElements {
    function(program, name).params[0].caller_elements
}

/// Counts the `FreeArray` statements of a body that walk their slots.
#[derive(Default)]
struct SlotWalks {
    count: usize,
}

impl HirVisit for SlotWalks {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::FreeArray {
            element_cleanup, ..
        } = &stmt.kind
        {
            if !matches!(element_cleanup, ArrayElementCleanup::None) {
                self.count += 1;
            }
        }
        walk_hir_stmt(self, stmt);
    }
}

fn slot_walks(program: &HirProgram, name: &str) -> usize {
    let mut walks = SlotWalks::default();
    walks.visit_block(&function(program, name).body);
    walks.count
}

#[test]
fn test_unique_array_params_sole_owner_caller_stamps_and_walks_the_slots() {
    let program = tests::analyze_code_uninlined(&format!(
        "{ITEM}{TOTAL}fn main() : i32 {{
    let mut items : Item[] = new Item[1];
    items[0] = new Item(3);
    return total(items) - 3;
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
    let mut items : Item[] = new Item[1];
    items[0] = new Item(3);
    let kept : Item = items[0];
    return total(items) - kept.v;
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
    let mut items : Item[] = new Item[1];
    items[0] = new Item(1);
    return total(items);
}}
fn main() : i32 {{
    let mut items : Item[] = new Item[1];
    items[0] = new Item(3);
    let kept : Item = items[0];
    return total(items) + fresh() - kept.v - 1;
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
    return total(items);
}}
fn main() : i32 {{
    let mut items : Item[] = new Item[1];
    items[0] = new Item(3);
    return relay(items) - 3;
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

#[test]
fn test_unique_array_params_uncalled_function_is_unproven() {
    let program = tests::analyze_code_uninlined(&format!(
        "{ITEM}{TOTAL}fn main() : i32 {{
    return 0;
}}
"
    ));
    assert_eq!(caller_elements(&program, "total"), CallerElements::Unproven);
}
