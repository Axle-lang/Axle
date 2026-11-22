//! The appearance walk's rows, one case each: a candidate the walk clears and
//! the neighbouring shape that disqualifies it.

use crate::tests::{self, FreeArrays};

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
    let releases = FreeArrays::of(&program, "main");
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
    assert_eq!(FreeArrays::of(&program, "main").walking, 0);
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
    assert_eq!(FreeArrays::of(&program, "main").walking, 0);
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
    let releases = FreeArrays::of(&program, "main");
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
    assert_eq!(FreeArrays::of(&program, "main").walking, 0);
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
    assert_eq!(FreeArrays::of(&program, "first").walking, 1);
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
    assert_eq!(FreeArrays::of(&program, "shifted").walking, 0);
}

/// An array of arrays whose slots this body filled with fresh buffers, and
/// whose inner scalars it reads and writes through them.
const BUFFERS: &str = "fn main() : i32 {
    let mut a : i32[][] = new i32[][2];
    a[0] = new i32[4];
    a[1] = new i32[4];
    a[0][0] = 1;
    a[1][a[0].length - 1] += 2;
";

#[test]
fn test_disqualify_buffers_filled_fresh_and_used_through_their_slots_walk_them() {
    let program =
        tests::analyze_code_uninlined(&format!("{BUFFERS}    return a[0][0] + a[1][3] - 3;\n}}\n"));
    let releases = FreeArrays::of(&program, "main");
    assert_eq!(releases.walking, 1);
    assert_eq!(releases.bare, 0);
}

#[test]
fn test_disqualify_buffer_slot_copied_into_another_slot_walks_nothing() {
    let program = tests::analyze_code_uninlined(&format!(
        "{BUFFERS}    a[1] = a[0];\n    return a[0][0] - 1;\n}}\n"
    ));
    assert_eq!(FreeArrays::of(&program, "main").walking, 0);
}

#[test]
fn test_disqualify_buffer_slot_named_by_a_local_walks_nothing() {
    let program = tests::analyze_code_uninlined(&format!(
        "{BUFFERS}    let row : i32[] = a[0];\n    return row[1];\n}}\n"
    ));
    assert_eq!(FreeArrays::of(&program, "main").walking, 0);
}

/// A hand `drop a[i]` empties its slot, so the walk still runs and skips it:
/// the inner buffer is released once, by the author.
#[test]
fn test_disqualify_buffer_slot_dropped_by_hand_keeps_the_walk_for_the_rest() {
    let program = tests::analyze_code_uninlined(&format!(
        "{BUFFERS}    drop a[0];\n    return a[1][3] - 2;\n}}\n"
    ));
    assert_eq!(FreeArrays::of(&program, "main").walking, 1);
}

/// `a = c` re-binds the candidate to storage the walk never examined.
#[test]
fn test_disqualify_buffer_array_rebound_to_another_name_walks_nothing() {
    let program = tests::analyze_code_uninlined(&format!(
        "{BUFFERS}    let mut c : i32[][] = new i32[][1];
    c[0] = new i32[4];
    a = c;
    return a[0][0];
}}
"
    ));
    assert_eq!(FreeArrays::of(&program, "main").walking, 0);
}
