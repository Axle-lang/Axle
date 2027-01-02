//! A whole dynamic array read of a field into a local, read off real front-end
//! output.
//!
//! The local is a view of the buffer the field owns. Reading it in place (an
//! index, a length, a loop) keeps the field single-owner, so a store that
//! replaces the buffer still releases the one it displaces. A view that leaves
//! the function, or that a store into the field may outlive, makes the field
//! shared, and the displaced buffer is left alone.

use axle_hir::program::HirProgram;
use axle_hir::stmt::HirStmtKind;

use crate::tests;

/// The class the cases read a field of, with the method that replaces it.
const RING: &str = "class Ring {
    pub(file) cells : i64[];
    Ring(size : i64) { self.cells = new i64[size]; }
    pub fn grow(mut self, size : i64) : void {
        var bigger : i64[] = new i64[size];
        for (i of 0..self.cells.length) { bigger[i] = self.cells[i]; }
        self.cells = bigger;
    }
}
";

/// Whether the method `grow` (`Class.grow`) releases the buffer its store
/// displaces.
fn grow_releases_the_displaced_buffer(program: &HirProgram, grow: &str) -> bool {
    let releases = tests::count_stmts(program, grow, |kind| {
        matches!(kind, HirStmtKind::FreeArray { .. })
    });
    releases > 0
}

/// Compiles `RING` followed by `user`, and answers
/// [`grow_releases_the_displaced_buffer`].
fn displaced_buffer_is_released(user: &str) -> bool {
    let program = tests::analyze_code_uninlined(&format!("{RING}{user}"));
    grow_releases_the_displaced_buffer(&program, "Ring.grow")
}

/// A view read by index and by length stays in the function, so the field
/// keeps one owner and its replaced buffer is released.
#[test]
fn test_array_view_read_in_place_keeps_the_displaced_release() {
    assert!(displaced_buffer_is_released(
        "fn total(r : Ring) : i64 {
    let c : i64[] = r.cells;
    var sum : i64 = 0;
    for (i of 0..c.length) { sum = sum + c[i]; }
    return sum;
}
fn main() : i32 {
    var r : Ring = new Ring(4);
    r.grow(8);
    return total(r) as i32;
}
"
    ));
}

/// A view handed back leaves the function: the buffer has a second holder.
#[test]
fn test_array_view_returned_drops_the_displaced_release() {
    assert!(!displaced_buffer_is_released(
        "fn handedBack(r : Ring) : i64[] {
    let c : i64[] = r.cells;
    return c;
}
fn main() : i32 { return 0; }
"
    ));
}

/// The function holding the view replaces the buffer under it: a read after
/// the store would read a released buffer, so the release is not emitted.
#[test]
fn test_array_view_outliving_a_store_drops_the_displaced_release() {
    assert!(!displaced_buffer_is_released(
        "fn stale(mut r : Ring) : i64 {
    let c : i64[] = r.cells;
    r.grow(8);
    return c[0];
}
fn main() : i32 { return 0; }
"
    ));
}

/// The body of a template calls through its bound, which names no function: no run executes
/// it, so it keeps no view. Its instances are read instead.
#[test]
fn test_array_view_only_a_template_could_keep_leaves_the_displaced_release() {
    let unused = "trait Maker<L> { fn make(self) : L; }
class Unused<L, S : Maker<L>> {
    source : S;
    Unused(own source : S) { self.source = source; }
    fn one(self) : L { return self.source.make(); }
}
";
    let viewed = "fn cellsOf(r : Ring) : i64[] { return r.cells; }
fn main() : i32 { return 0; }
";
    assert!(displaced_buffer_is_released(viewed));
    assert!(displaced_buffer_is_released(&format!("{unused}{viewed}")));
}

/// An instance of a template that keeps the view does run.
#[test]
fn test_array_view_an_instance_keeps_drops_the_displaced_release() {
    let keeper = "class Keeper<T> {
    kept : T;
    Keeper(own first : T) { self.kept = first; }
    pub fn first(self, mut r : Ring) : i64 { let c = r.cells; r.grow(8); return c[0]; }
}
";
    let unused = "fn main() : i32 { return 0; }";
    let used = "fn main() : i32 {
    var r = new Ring(2);
    let k = new Keeper<i32>(1);
    return k.first(mut r) as i32;
}";
    assert!(displaced_buffer_is_released(&format!("{keeper}{unused}")));
    assert!(!displaced_buffer_is_released(&format!("{keeper}{used}")));
}

/// A generic function is a template too: only the call that builds an instance counts.
#[test]
fn test_array_view_a_generic_function_keeps_counts_once_called() {
    let late =
        "fn late<T>(own first : T, mut r : Ring) : i64 { let c = r.cells; r.grow(8); return c[0]; }
";
    let unused = "fn main() : i32 { return 0; }";
    let used = "fn main() : i32 { var r = new Ring(2); return late<i32>(1, mut r) as i32; }";
    assert!(displaced_buffer_is_released(&format!("{late}{unused}")));
    assert!(!displaced_buffer_is_released(&format!("{late}{used}")));
}

/// An instance reached only through another instance runs as well.
#[test]
fn test_array_view_an_instance_inside_an_instance_drops_the_displaced_release() {
    let nested = "class Inner<T> {
    kept : T;
    Inner(own k : T) { self.kept = k; }
    pub fn first(self, mut r : Ring) : i64 { let c = r.cells; r.grow(8); return c[0]; }
}
class Outer<T> {
    inner : Inner<T>;
    Outer(own k : T) { self.inner = new Inner<T>(k); }
    pub fn first(self, mut r : Ring) : i64 { return self.inner.first(mut r); }
}
";
    let unused = "fn main() : i32 { return 0; }";
    let used = "fn main() : i32 {
    var r = new Ring(2);
    let k = new Outer<i32>(1);
    return k.first(mut r) as i32;
}";
    assert!(displaced_buffer_is_released(&format!("{nested}{unused}")));
    assert!(!displaced_buffer_is_released(&format!("{nested}{used}")));
}

/// A class whose array field holds objects, with the method that replaces it.
const BAG: &str = "class Node {
    pub v : i64;
    Node(v : i64) { self.v = v; }
}
class Bag {
    pub(file) items : Node[];
    Bag(size : i64) { self.items = new Node[size]; }
    pub fn grow(mut self, size : i64) : void {
        self.items = new Node[size];
    }
}
";

/// A view of a buffer of objects stays an alias: the slots' owner proof does
/// not see a store through the local, so the field keeps no release.
#[test]
fn test_array_view_of_objects_drops_the_displaced_release() {
    let program = tests::analyze_code_uninlined(&format!(
        "{BAG}fn first(b : Bag) : i64 {{
    let items : Node[] = b.items;
    return items.length;
}}
fn main() : i32 {{
    var b : Bag = new Bag(2);
    b.grow(4);
    return 0;
}}
"
    ));
    assert!(!grow_releases_the_displaced_buffer(&program, "Bag.grow"));
}

/// The name a loop walks the same buffer under is no source's to store through, so it only
/// matters whether the buffer is replaced while the loop runs.
#[test]
fn test_array_view_of_objects_a_loop_walks_leaves_the_displaced_release() {
    let released_beside = |body: &str| {
        let program = tests::analyze_code_uninlined(&format!(
            "{BAG}fn total(mut b : Bag) : i64 {{ var s : i64 = 0; {body} return s; }}
fn main() : i32 {{ return 0; }}"
        ));
        grow_releases_the_displaced_buffer(&program, "Bag.grow")
    };
    assert!(released_beside(
        "b.grow(1); for (n of b.items) { s = s + n.v; }"
    ));
    assert!(released_beside(
        "for (n of b.items) { s = s + n.v; } b.grow(3);"
    ));
    assert!(!released_beside(
        "for (n of b.items) { s = s + n.v; b.grow(3); }"
    ));
}

/// Whether `Ring.grow` releases the buffer it displaces beside `reader`, a function
/// called with the field and what follows it in `arguments`.
fn released_beside_a_reader(reader: &str, arguments: &str) -> bool {
    displaced_buffer_is_released(&format!(
        "{reader}
fn show(r : Ring) : i64 {{ return read(r.cells{arguments}); }}
fn main() : i32 {{ var r = new Ring(2); r.grow(4); return show(r) as i32; }}
"
    ))
}

/// The function the field is lent to takes the address of something else: a pointer to
/// a number or to a text cannot put another buffer in the field.
#[test]
fn test_array_lent_beside_the_address_of_another_value_keeps_the_displaced_release() {
    let readers = [
        (
            "fn read(raw : i64[], n : i64) : i64 { unsafe { return raw[0] + *(&n); } }",
            ", 1",
        ),
        (
            "fn read(raw : i64[], text : string) : i64 { unsafe { return raw[0] + *((&text) as ptr<i64>); } }",
            ", \"abc\"",
        ),
        (
            "fn read(raw : i64[]) : i64 { var n : i64 = 1; unsafe { *(&n) = 2; } return raw[0] + n; }",
            "",
        ),
        // One call further down.
        (
            "fn word(text : string) : i64 { unsafe { return *((&text) as ptr<i64>); } }
fn read(raw : i64[], text : string) : i64 { return raw.length + word(text); }",
            ", \"abc\"",
        ),
        // The address of another array.
        (
            "fn read(raw : i64[], other : i64[]) : i64 { unsafe { let at = &other[0]; return raw[0] + *at; } }",
            ", [1, 2]",
        ),
        // The address of a field of another class.
        (
            "class Counter { pub n : i64; Counter() { self.n = 1; } }
fn read(raw : i64[]) : i64 { let c = new Counter(); unsafe { return raw[0] + *(&c.n); } }",
            "",
        ),
    ];
    for (reader, arguments) in readers {
        assert!(released_beside_a_reader(reader, arguments), "{reader}");
    }
}

/// The function the field is lent to really gives the array a second holder, or replaces
/// it: an address taken beside that changes nothing.
#[test]
fn test_array_kept_by_its_reader_drops_the_displaced_release() {
    let handed_back =
        "fn read(raw : i64[], n : i64) : i64[] { unsafe { let at = &n; } return raw; }
fn show(mut r : Ring) : i64 {
    let c = read(r.cells, 1);
    r.grow(8);
    return c[0];
}
fn main() : i32 { return 0; }
";
    let replaced = "fn read(raw : i64[], mut r : Ring, n : i64) : i64 {
    unsafe { let at = &n; }
    r.grow(8);
    return raw[0];
}
fn show(mut r : Ring) : i64 { return read(r.cells, mut r, 1); }
fn main() : i32 { return 0; }
";
    for user in [handed_back, replaced] {
        assert!(!displaced_buffer_is_released(user), "{user}");
    }
}

/// A pointer into the viewed buffer outlives the name it was taken through.
#[test]
fn test_array_view_pointed_into_across_a_store_drops_the_displaced_release() {
    let reading = |between: &str| {
        displaced_buffer_is_released(&format!(
            "fn stale(mut r : Ring) : i64 {{
    let c : i64[] = r.cells;
    unsafe {{
        let at = &c[0];
        {between}
        return *at;
    }}
}}
fn main() : i32 {{ return 0; }}
"
        ))
    };
    assert!(reading("r.cells[0] = 5;"));
    assert!(!reading("r.grow(8);"));
}
