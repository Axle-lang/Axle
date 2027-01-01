//! An array lent to a function, off real front-end output: a store over the array, or into
//! one of its slots, still releases what it displaces when the function keeps none of the
//! objects and cannot replace one while it runs.

use axle_hir::program::HirProgram;
use axle_hir::stmt::HirStmtKind;

use crate::tests::{self, FreeArrays};

const SHELF: &str = "class Cell { pub v : i32; Cell(v : i32) { self.v = v; } }
class Shelf {
    pub cells : Cell[];
    Shelf() { self.cells = new Cell[2]; }
    pub fn refill(mut self) : void { self.cells = new Cell[2]; }
    pub fn change(mut self) : void { self.cells[0] = new Cell(2); }
}
class Keep { pub cell : Cell; Keep() { self.cell = new Cell(0); } }
fn look(cells : Cell[]) : i32 { return cells[0].v; }
fn walk(cells : Cell[]) : i32 { var s = 0; for (c of cells) { s = s + c.v; } return s; }
fn relay(cells : Cell[]) : i32 { return look(cells); }
fn down(cells : Cell[], n : i32) : i32 { if (n == 0) { return look(cells); } return down(cells, n - 1); }
fn renew(mut cells : Cell[]) : void { cells[1] = new Cell(5); }
fn first(cells : Cell[]) : Cell { return cells[0]; }
";

fn program_of(callee: &str, body: &str) -> HirProgram {
    tests::analyze_code_uninlined(&format!(
        "{SHELF}{callee}
fn job() : i32 {{ var shelf = new Shelf(); var keep = new Keep(); {body} }}
fn main() : i32 {{ return 0; }}"
    ))
}

/// What the two stores over `cells` release with the object or the array they displace.
#[derive(Debug, PartialEq, Eq)]
struct Released {
    by_the_slot: bool,
    with_the_array: bool,
}

const BOTH: Released = Released {
    by_the_slot: true,
    with_the_array: true,
};
const NEITHER: Released = Released {
    by_the_slot: false,
    with_the_array: false,
};

/// What `Shelf` releases when `job` runs `body`, beside the function `callee`.
fn released_beside(callee: &str, body: &str) -> Released {
    let program = program_of(callee, body);
    let slots = tests::count_stmts(&program, "Shelf.change", |kind| {
        matches!(kind, HirStmtKind::ReclaimSlot { .. })
    });
    Released {
        by_the_slot: slots == 1,
        with_the_array: FreeArrays::of(&program, "Shelf.refill").walking == 1,
    }
}

#[test]
fn test_lent_objects_a_callee_that_only_looks_changes_nothing() {
    let bodies = [
        "return look(shelf.cells);",
        "return walk(shelf.cells) + relay(shelf.cells);",
        "return down(shelf.cells, 3);",
        "let n = look(shelf.cells); shelf.change(); shelf.refill(); return n + look(shelf.cells);",
    ];
    for body in bodies {
        assert_eq!(released_beside("", body), BOTH, "{body}");
    }
}

/// The callee gives an object a second holder, or the caller keeps the name it got back.
#[test]
fn test_lent_objects_an_object_named_elsewhere_is_left_alone() {
    let cases = [
        (
            "fn park(cells : Cell[], mut keep : Keep) : void { keep.cell = cells[0]; }",
            "park(shelf.cells, mut keep); return 0;",
        ),
        (
            "fn copy(cells : Cell[], mut into : Cell[]) : void { into[0] = cells[0]; }",
            "var mine = new Cell[1]; copy(shelf.cells, mut mine); return mine[0].v;",
        ),
        (
            "fn twice(mut cells : Cell[]) : void { cells[1] = cells[0]; }",
            "twice(mut shelf.cells); return 0;",
        ),
        ("", "return first(shelf.cells).v;"),
        (
            "",
            "let kept = first(shelf.cells); shelf.change(); shelf.refill(); return kept.v;",
        ),
    ];
    for (callee, body) in cases {
        assert_eq!(released_beside(callee, body), NEITHER, "{callee} {body}");
    }
}

/// The callee reaches the array a second time, through its holder, and replaces what it
/// still reads.
#[test]
fn test_lent_objects_a_callee_that_may_replace_them_leaves_them_alone() {
    let callees = [
        "fn act(cells : Cell[], mut shelf : Shelf) : i32 { let c = cells[0]; shelf.change(); return c.v; }",
        "fn act(cells : Cell[], mut shelf : Shelf) : i32 { let c = cells[0]; shelf.cells[0] = new Cell(3); return c.v; }",
        "fn act(cells : Cell[], mut shelf : Shelf) : i32 { shelf.refill(); return cells[0].v; }",
        "fn deep(cells : Cell[], mut shelf : Shelf) : i32 { let c = cells[0]; shelf.change(); return c.v; }
fn act(cells : Cell[], mut shelf : Shelf) : i32 { return deep(cells, mut shelf); }",
    ];
    for callee in callees {
        let released = released_beside(callee, "return act(shelf.cells, mut shelf);");
        assert_eq!(released, NEITHER, "{callee}");
    }
}

/// A store into a slot of the array it borrows may be a store into the field.
#[test]
fn test_lent_objects_a_callee_that_stores_into_the_array_leaves_them_alone() {
    let released = released_beside("", "renew(mut shelf.cells); return 0;");
    assert_eq!(released, NEITHER);
}

/// A body nobody can name may keep the objects, or replace them.
#[test]
fn test_lent_objects_an_unknown_callee_leaves_them_alone() {
    let program = tests::analyze_code_uninlined(&format!(
        "{SHELF}fn job(shelf : Shelf, run : (Cell[]) => i32) : i32 {{ return run(shelf.cells); }}
fn main() : i32 {{ return 0; }}"
    ));
    assert_eq!(FreeArrays::of(&program, "Shelf.refill").walking, 0);
}

/// A library is compiled before the programs that implement its traits, so the bodies of
/// `read` are not all known. None of them can release a row of an array `job` holds alone.
#[test]
fn test_lent_objects_a_trait_a_later_program_can_implement_keeps_a_local_array_proven() {
    let library = tests::analyze_stdlib_module(
        "struct Row { numbers : i32[]; }
trait Reader { fn read(self, rows : Row[]) : i64; }
class Counter : Reader { Counter() { } pub fn read(self, rows : Row[]) : i64 { return rows.length; } }
fn job(reader : Reader) : i64 {
    let rows = new Row[2];
    rows[0] = Row { numbers: new i32[3] };
    let read = reader.read(rows);
    rows[0] = Row { numbers: new i32[4] };
    return read;
}",
    )
    .expect("the library module is valid");
    let released = tests::count_stmts(&library, "job", |kind| {
        matches!(kind, HirStmtKind::ReclaimSlot { .. })
    });
    assert!(released > 0);
}

/// Whether the store into the slot of a local array releases what it displaces.
fn local_store_releases(before: &str, after: &str) -> bool {
    let program = program_of(
        "",
        &format!("let mine = new Cell[2]; mine[0] = new Cell(1); {before} mine[0] = new Cell(2); {after}"),
    );
    tests::count_stmts(&program, "job", |kind| {
        matches!(kind, HirStmtKind::ReclaimSlot { .. })
    }) > 0
}

#[test]
fn test_lent_objects_a_local_array_releases_the_object_it_replaces() {
    assert!(local_store_releases(
        "let n = look(mine);",
        "return n + walk(mine);"
    ));
    assert!(local_store_releases(
        "renew(mut mine);",
        "return relay(mine);"
    ));
}

#[test]
fn test_lent_objects_a_local_array_keeps_an_object_still_named() {
    assert!(!local_store_releases(
        "let kept = first(mine);",
        "return kept.v;"
    ));
}
