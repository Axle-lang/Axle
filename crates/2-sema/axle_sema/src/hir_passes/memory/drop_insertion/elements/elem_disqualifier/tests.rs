//! The appearance walk's rows, one case each: a candidate the walk clears and
//! the neighbouring shape that disqualifies it.

use axle_hir::visitor::{walk_hir_stmt, HirVisit};
use axle_hir::{ArrayElementCleanup, HirProgram, HirStmt, HirStmtKind};

use crate::tests;

/// A producer whose result's slots the caller alone owns.
const MK: &str = "class Node {
    pub n : i32;
    constructor(n : i32) { self.n = n; }
    drop() { self.n = 0; }
}
@inline(never)
fn mk(base : i32) : Node[] {
    let mut x : Node[] = new Node[2];
    x[0] = new Node(base);
    x[1] = new Node(base + 1);
    return x;
}
";

/// The `FreeArray` statements of `main`, split by whether they walk the slots.
#[derive(Default)]
struct Releases {
    walking: usize,
    bare: usize,
}

impl HirVisit for Releases {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::FreeArray {
            element_cleanup, ..
        } = &stmt.kind
        {
            match element_cleanup {
                ArrayElementCleanup::None => self.bare += 1,
                _ => self.walking += 1,
            }
        }
        walk_hir_stmt(self, stmt);
    }
}

fn main_releases(program: &HirProgram) -> Releases {
    let main = program
        .functions
        .iter()
        .find(|f| f.name == "main")
        .expect("the fixture declares main");
    let mut releases = Releases::default();
    releases.visit_block(&main.body);
    releases
}

#[test]
fn test_disqualify_rebinding_to_an_acquired_buffer_walks_both_generations() {
    let program = tests::analyze_code_uninlined(&format!(
        "{MK}fn main() : i32 {{
    let mut a : Node[] = mk(1);
    a = mk(5);
    return a[0].n - 5;
}}
"
    ));
    let releases = main_releases(&program);
    assert_eq!(releases.walking, 2);
    assert_eq!(releases.bare, 0);
}

#[test]
fn test_disqualify_rebinding_under_a_live_element_name_walks_nothing() {
    let program = tests::analyze_code_uninlined(&format!(
        "{MK}fn main() : i32 {{
    let mut a : Node[] = mk(1);
    let kept : Node = a[0];
    a = mk(5);
    return kept.n + a[0].n - 6;
}}
"
    ));
    assert_eq!(main_releases(&program).walking, 0);
}

#[test]
fn test_disqualify_rebinding_to_a_borrowed_buffer_walks_nothing() {
    let program = tests::analyze_code_uninlined(&format!(
        "{MK}fn main() : i32 {{
    let b : Node[] = mk(9);
    let mut a : Node[] = mk(1);
    a = b;
    return a[0].n - 9;
}}
"
    ));
    assert_eq!(main_releases(&program).walking, 0);
}

/// The `FreeArray` statements of the function named `name`.
fn releases_of(program: &HirProgram, name: &str) -> Releases {
    let f = program
        .functions
        .iter()
        .find(|f| f.name == name)
        .expect("the fixture declares the function");
    let mut releases = Releases::default();
    releases.visit_block(&f.body);
    releases
}

#[test]
fn test_disqualify_second_name_of_a_rebound_array_walks_both_generations() {
    let program = tests::analyze_code_uninlined(&format!(
        "{MK}fn main() : i32 {{
    let mut a : Node[] = mk(1);
    let b : Node[] = a;
    a = mk(5);
    return a[0].n + b[0].n - 6;
}}
"
    ));
    let releases = main_releases(&program);
    assert_eq!(
        releases.walking, 2,
        "each generation is walked by its own name"
    );
    assert_eq!(releases.bare, 0);
}

#[test]
fn test_disqualify_second_name_lent_away_refuses_its_whole_group() {
    let program = tests::analyze_code_uninlined(&format!(
        "{MK}@inline(never)
fn count(xs : Node[]) : i32 {{ return xs.length; }}
fn main() : i32 {{
    let a : Node[] = mk(1);
    let b : Node[] = a;
    return count(b) - 2;
}}
"
    ));
    assert_eq!(main_releases(&program).walking, 0);
}

#[test]
fn test_disqualify_returned_stable_slot_is_taken_out_before_the_walk() {
    let program = tests::analyze_code_uninlined(&format!(
        "{MK}@inline(never)
fn first() : Node {{
    let mut all : Node[] = mk(1);
    return all[0];
}}
fn main() : i32 {{
    let n : Node = first();
    return n.n - 1;
}}
"
    ));
    assert_eq!(releases_of(&program, "first").walking, 1);
}

#[test]
fn test_disqualify_returned_computed_slot_walks_nothing() {
    let program = tests::analyze_code_uninlined(&format!(
        "{MK}@inline(never)
fn shifted(i : i32) : Node {{
    let mut all : Node[] = mk(1);
    return all[i + 1];
}}
fn main() : i32 {{
    let n : Node = shifted(0);
    return n.n - 2;
}}
"
    ));
    assert_eq!(releases_of(&program, "shifted").walking, 0);
}
