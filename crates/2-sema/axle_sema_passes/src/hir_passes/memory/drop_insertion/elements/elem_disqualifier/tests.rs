//! The appearance walk's rows, one case each: a candidate the walk clears and
//! the neighbouring shape that disqualifies it.

use crate::tests::{self, FreeArrays};

/// A producer whose result's slots the caller alone owns.
const MK: &str = "class Node {
    pub n : i32;
    Node(n : i32) { self.n = n; }
    drop() { self.n = 0; }
}
@inline(never)
fn mk(base : i32) : Node[] {
    var x : Node[] = new Node[2];
    x[0] = new Node(base);
    x[1] = new Node(base + 1);
    return x;
}
";

#[test]
fn test_disqualify_rebinding_to_an_acquired_buffer_walks_both_generations() {
    let program = tests::analyze_code_uninlined(&format!(
        "{MK}fn main() : i32 {{
    var a : Node[] = mk(1);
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
    var a : Node[] = mk(1);
    let kept : Node = a[0];
    a = mk(5);
    return kept.n + a[0].n - 6;
}}
"
    ));
    assert_eq!(FreeArrays::of(&program, "main").walking, 0);
}

/// The two names are one group: each buffer is walked by the name that keeps it.
#[test]
fn test_disqualify_rebinding_to_another_array_walks_both() {
    let program = tests::analyze_code_uninlined(&format!(
        "{MK}fn main() : i32 {{
    let b : Node[] = mk(9);
    var a : Node[] = mk(1);
    a = b;
    return a[0].n - 9;
}}
"
    ));
    assert_eq!(FreeArrays::of(&program, "main").walking, 2);
}

#[test]
fn test_disqualify_second_name_of_a_rebound_array_walks_both_generations() {
    let program = tests::analyze_code_uninlined(&format!(
        "{MK}fn main() : i32 {{
    var a : Node[] = mk(1);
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

/// `park` gives an object of the array a second owner, whichever name lends it.
#[test]
fn test_disqualify_second_name_lent_to_a_parking_callee_refuses_its_whole_group() {
    let program = tests::analyze_code_uninlined(&format!(
        "{MK}@inline(never)
fn park(xs : Node[], mut kept : Node[]) : void {{ kept[0] = xs[0]; }}
fn main() : i32 {{
    let a : Node[] = mk(1);
    let b : Node[] = a;
    var kept : Node[] = new Node[1];
    park(b, mut kept);
    return kept[0].n - 1;
}}
"
    ));
    assert_eq!(FreeArrays::of(&program, "main").walking, 0);
}

#[test]
fn test_disqualify_second_name_lent_to_a_looking_callee_is_walked_once() {
    let program = tests::analyze_code_uninlined(&format!(
        "{MK}@inline(never)
fn count(xs : Node[]) : i32 {{ return xs.length as i32; }}
fn main() : i32 {{
    let a : Node[] = mk(1);
    let b : Node[] = a;
    return count(b) - 2;
}}
"
    ));
    assert_eq!(FreeArrays::of(&program, "main").walking, 1);
}

#[test]
fn test_disqualify_returned_stable_slot_is_taken_out_before_the_walk() {
    let program = tests::analyze_code_uninlined(&format!(
        "{MK}@inline(never)
fn first() : Node {{
    var all : Node[] = mk(1);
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
fn test_disqualify_returned_computed_slot_walks_the_others() {
    let program = tests::analyze_code_uninlined(&format!(
        "{MK}@inline(never)
fn shifted(i : i32) : Node {{
    var all : Node[] = mk(1);
    return all[i + 1];
}}
fn main() : i32 {{
    let n : Node = shifted(0);
    return n.n - 2;
}}
"
    ));
    assert_eq!(FreeArrays::of(&program, "shifted").walking, 1);
}

/// An array of arrays whose slots this body filled with fresh buffers, and
/// whose inner scalars it reads and writes through them.
const BUFFERS: &str = "fn main() : i32 {
    var a : i32[][] = new i32[][2];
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

/// A name for a row is read like the row itself; put in another slot, it gives the
/// row a second owner.
#[test]
fn test_disqualify_buffer_slot_named_by_a_local_walks_only_while_it_is_read() {
    let cases = [
        ("return row[1];", 1),
        ("row[1] = 4; return row[1] + row.length as i32;", 1),
        ("a[1] = row; return a[0][0];", 0),
    ];
    for (rest, walking) in cases {
        let program = tests::analyze_code_uninlined(&format!(
            "{BUFFERS}    let row : i32[] = a[0];\n    {rest}\n}}\n"
        ));
        assert_eq!(FreeArrays::of(&program, "main").walking, walking, "{rest}");
    }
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

/// A buffer of buffers is judged like a buffer of objects.
#[test]
fn test_disqualify_buffer_array_rebound_to_another_name_walks_both() {
    let program = tests::analyze_code_uninlined(&format!(
        "{BUFFERS}    var c : i32[][] = new i32[][1];
    c[0] = new i32[4];
    a = c;
    return a[0][0];
}}
"
    ));
    assert_eq!(FreeArrays::of(&program, "main").walking, 2);
}

/// Objects a holder keeps, and two ways to lend one.
const LENDING: &str = "class Node {
    pub n : i32;
    Node(n : i32) { self.n = n; }
    drop() { self.n = 0; }
}
class Holder { pub n : Node; Holder() { self.n = new Node(7); } }
fn held(h : Shared<Holder>) : Node { return h.n; }
fn fresh() : Node { return new Node(3); }
";

/// How many arrays `main` releases object by object, `made` handing it one built
/// by `body`.
fn arrays_walked_by_the_caller(body: &str) -> usize {
    let program = tests::analyze_code_uninlined(&format!(
        "{LENDING}fn made(h : Shared<Holder>, some : bool) : Node[] {{ {body} }}
fn main() : i32 {{
    let h : Shared<Holder> = share new Holder();
    let got : Node[] = made(h, true);
    return got[0].n + h.n.n;
}}
"
    ));
    FreeArrays::of(&program, "main").walking
}

/// A returned literal fills its slots on the way to the array it names, and a
/// slot filled with a lent object is still its holder's.
#[test]
fn test_disqualify_a_returned_literal_of_lent_objects_walks_nothing() {
    for body in [
        "return [ held(h) ];",
        "return [ new Node(1), held(h) ];",
        "return [ held(h), fresh() ];",
        "let xs : Node[] = [ held(h) ]; return xs;",
        "var xs : Node[] = [ new Node(1) ]; xs = [ held(h) ]; return xs;",
        "var xs : Node[]; xs = [ held(h) ]; return xs;",
        "if (some) { return [ new Node(1) ]; } return [ held(h) ];",
    ] {
        assert_eq!(arrays_walked_by_the_caller(body), 0, "{body}");
    }
}

#[test]
fn test_disqualify_a_returned_literal_of_new_objects_walks_them() {
    for body in [
        "return [ new Node(1) ];",
        "return [ new Node(1), fresh() ];",
        "let xs : Node[] = [ new Node(1), fresh() ]; return xs;",
        "if (some) { return [ new Node(1) ]; } return [ fresh(), fresh() ];",
    ] {
        assert_eq!(arrays_walked_by_the_caller(body), 1, "{body}");
    }
}

/// A row written as a literal is a buffer its slot alone holds, and so is one the
/// function was given with `own`: the array releases both. The parameter keeps a release
/// of its own, behind the flag its move into the slot sets.
#[test]
fn test_disqualify_rows_the_array_alone_holds_are_released_by_it() {
    for (param, rows, flagged_releases) in [
        ("row", "[[1, 2], [3]]", 0),
        ("row", "[new i32[2], [3]]", 0),
        ("own row", "[row, [3]]", 1),
    ] {
        let program = tests::analyze_code_uninlined(&format!(
            "fn read({param} : i32[]) : i32 {{
    let rows : i32[][] = {rows};
    return rows[1][0];
}}
fn main() : i32 {{ return 0; }}
"
        ));
        let callee = FreeArrays::of(&program, "read");
        let released = (callee.walking, callee.bare);
        assert_eq!(released, (1, flagged_releases), "{param}: {rows}");
    }
}

/// A row passed without `own` may be a slot of an array its caller still reads, so the
/// array it is put in frees its own buffer and none of its rows.
#[test]
fn test_disqualify_row_the_caller_may_still_hold_is_not_released_by_the_array() {
    let program = tests::analyze_code_uninlined(
        "fn read(row : i32[]) : i32 {
    let rows : i32[][] = [row, [3]];
    return rows[1][0];
}
fn main() : i32 {
    let grid : i32[][] = [[7, 8], [9, 9]];
    let first = read(grid[0]);
    return first + grid[0][0];
}
",
    );
    let callee = FreeArrays::of(&program, "read");
    assert_eq!((callee.walking, callee.bare), (0, 1));
}

/// An array of objects that each hold one more, ways to hand the inner one back, and
/// places that outlive the array.
const INSIDE: &str = "class Node {
    pub v : i32;
    pub next : Node | null;
    Node(v : i32) { self.v = v; self.next = null; }
    drop() { self.v = 0; }
}
class Cell {
    pub item : Node;
    pub marks : i32[];
    pub slot : Slot;
    Cell(v : i32) {
        self.item = new Node(v);
        self.marks = new i32[3];
        self.slot = Slot::Full(new Case(v));
    }
    drop() { }
}
class Case { pub n : Node; Case(v : i32) { self.n = new Node(v); } }
enum Slot { Empty, Full(Case), Count(i32) }
class Hold { pub n : Node; Hold() { self.n = new Node(1); } }
@inline(never)
fn pick(c : Cell) : Node { return c.item; }
@inline(never)
fn same(n : Node) : i32 { return n.v; }
@inline(never)
fn inner(c : Case) : Node { return c.n; }
";

/// How many arrays of `Cell` the body of `job` releases object by object.
fn cells_walked(rest: &str) -> usize {
    let program = tests::analyze_code_uninlined(&format!(
        "{INSIDE}fn job(mut h : Hold, some : bool) : i32 {{
    let a : Cell[] = new Cell[2];
    a[0] = new Cell(5);
    h.n = new Node(8);
    {rest}
}}
fn main() : i32 {{
    var h = new Hold();
    return job(mut h, true);
}}
"
    ));
    FreeArrays::of(&program, "job").walking
}

/// The array's walk releases the inner object with its cell, so a holder that
/// outlives the array would release it a second time.
#[test]
fn test_disqualify_an_inner_object_given_to_a_longer_lived_holder_walks_nothing() {
    let rests = [
        "h.n = a[0].item; return 0;",
        "h.n = pick(a[0]); return 0;",
        "let k = a[0].item; h.n = k; return 0;",
        "let k = pick(a[0]); h.n = k; return 0;",
        "let k = pick(a[0]); let l = k; h.n = l; return 0;",
        "let c = a[0]; let k = pick(c); h.n = k; return 0;",
        "h.n = some ? a[0].item : new Node(2); return 0;",
        "let b = new Node[1]; b[0] = a[0].item; return b[0].v;",
        "let b = new Node[1]; b[0] = pick(a[0]); return b[0].v;",
        "var k = new Node(2); k = pick(a[0]); return k.v;",
        "match a[0].slot { Slot::Full(c) => { h.n = inner(c); }, _ => { } } return 0;",
        "let c = a[0]; match c.slot { Slot::Full(k) => { h.n = inner(k); }, _ => { } } return 0;",
    ];
    for rest in rests {
        assert_eq!(cells_walked(rest), 0, "{rest}");
    }
}

/// Looking at what a slot's object holds, however deep, gives it to nobody.
#[test]
fn test_disqualify_an_inner_object_only_looked_at_keeps_the_walk() {
    let rests = [
        "return a[0].item.v;",
        "a[0].item.v = 3; return a[0].item.v;",
        "a[0].marks[1] = 4; return a[0].marks[1];",
        "return a[0].marks.length as i32;",
        "return same(a[0].item);",
        "return same(pick(a[0]));",
        "return pick(a[0]).v;",
        "pick(a[0]); return 0;",
        "let k = a[0].item; return k.v;",
        "let k = pick(a[0]); return k.v + same(k);",
        "return a[0].item.next == null ? 1 : 0;",
        "return match a[0].slot { Slot::Full(k) => k.n.v, Slot::Count(c) => c, _ => 0 };",
        "return match a[0].slot { Slot::Full(k) => same(k.n), _ => 0 };",
        "return same(h.n = new Node(3)) + same(a[0].item = new Node(4));",
        "var t = 0; for m of a[0].marks { t += m; } return t;",
    ];
    for rest in rests {
        assert_eq!(cells_walked(rest), 1, "{rest}");
    }
}
