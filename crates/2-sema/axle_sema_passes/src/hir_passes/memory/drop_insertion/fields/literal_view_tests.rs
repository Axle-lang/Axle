//! A field carried by a struct literal, off real front-end output.
//!
//! The struct is a view of the field under another shape. A store into the field
//! releases what it displaces only where no copy of the view can still be read.

use axle_hir::stmt::HirStmtKind;

use crate::tests;

const HOLDER: &str = "class Part {
    pub value : i32;
    Part(value : i32) { self.value = value; }
}
struct Pack { pub cells : i32[]; pub count : i32; }
struct Crate { pub pack : Pack; pub part : Part | null; }
class Holder {
    pub cells : i32[];
    pub part : Part | null;
    Holder() { self.cells = new i32[4]; self.part = null; }
    pub fn pack(self) : Pack { return Pack { cells: self.cells, count: 1 }; }
    pub fn crated(self) : Crate {
        return Crate { pack: Pack { cells: self.cells, count: 1 }, part: self.part };
    }
}
fn replace(mut h : Holder) : void { h.cells = new i32[8]; }
fn first(cells : i32[]) : i32 { return cells[0]; }
fn total(pack : Pack) : i32 { return pack.cells[0] + pack.count; }
fn replacedMeanwhile(pack : Pack, mut h : Holder) : i32 { replace(mut h); return pack.cells[0]; }
";

/// Whether the store of `replace` releases the buffer it displaces, in a program that
/// also holds `user`.
fn releases_the_replaced_buffer(user: &str) -> bool {
    let program =
        tests::analyze_code_uninlined(&format!("{HOLDER}{user}\nfn main() : i32 {{ return 0; }}"));
    let releases = tests::count_stmts(&program, "replace", |kind| {
        matches!(kind, HirStmtKind::FreeArray { .. })
    });
    releases > 0
}

/// `body`, in a function that may replace the buffer.
fn job(body: &str) -> String {
    format!("fn job(mut h : Holder, c : bool) : i32 {{ {body} }}")
}

/// A struct read before any store, or whose copy is read in a function that stores
/// nothing.
#[test]
fn test_literal_view_that_meets_no_store_releases_the_replaced_buffer() {
    let bodies = [
        "let p = h.pack(); return p.cells[0];",
        "let p = h.pack(); return (p.cells.length as i32) + p.count;",
        "let p = h.pack(); var s = 0; for x of p.cells { s = s + x; } return s;",
        "let p = h.pack(); return first(p.cells);",
        "let p = h.pack(); let cells = p.cells; return cells[0];",
        "let p = h.pack(); p.cells[1] = 4; return p.cells[1];",
        "let p = Pack { cells: h.cells, count: 2 }; return p.cells[0];",
        "let p = h.crated(); return p.pack.cells[0] + (p.part?.value ?? 0);",
        "let p = c ? h.pack() : h.pack(); return p.cells[0];",
        "return h.pack().cells[0];",
    ];
    for body in bodies {
        let user = format!("fn job(h : Holder, c : bool) : i32 {{ {body} }}");
        assert!(releases_the_replaced_buffer(&user), "{body}");
    }
}

/// The struct is read after the buffer may have been replaced.
#[test]
fn test_literal_view_read_after_a_replacement_keeps_the_buffer() {
    let bodies = [
        "let p = h.pack(); replace(mut h); return p.cells[0];",
        "let p = h.pack(); h.cells = new i32[2]; return p.cells[0];",
        "let p = h.pack(); let cells = p.cells; replace(mut h); return cells[0];",
        "let p = h.pack(); var s = 0; for x of p.cells { replace(mut h); s = s + x; } return s;",
        "let p = Pack { cells: h.cells, count: 2 }; replace(mut h); return p.cells[0];",
        "let p = h.crated(); replace(mut h); return p.pack.cells[0];",
        "let p = c ? h.pack() : Pack { cells: h.cells, count: 3 }; replace(mut h); return p.cells[0];",
        "let a = h.pack().cells; replace(mut h); return a[0];",
        "var s = 0; for x of h.pack().cells { replace(mut h); s = s + x; } return s;",
        "return replacedMeanwhile(h.pack(), mut h);",
        "let p = h.pack(); return replacedMeanwhile(p, mut h);",
    ];
    for body in bodies {
        assert!(!releases_the_replaced_buffer(&job(body)), "{body}");
    }
}

/// A function that returns the struct another one gave hands on the same view: the
/// buffer is kept only for a caller that reads it after the replacement.
#[test]
fn test_literal_view_handed_on_is_judged_where_it_is_read() {
    let relays = [
        "fn relay(h : Holder) : Pack { return h.pack(); }
fn cellOf(pack : Pack) : i32 { return pack.cells[0]; }",
        "fn relay(h : Holder) : i32[] { return h.pack().cells; }
fn cellOf(cells : i32[]) : i32 { return cells[0]; }",
    ];
    for relay in relays {
        let read_first = job("let seen = cellOf(relay(h)); replace(mut h); return seen;");
        let read_last = job("let seen = relay(h); replace(mut h); return cellOf(seen);");
        assert!(releases_the_replaced_buffer(relay), "{relay}");
        assert!(
            releases_the_replaced_buffer(&format!("{relay}\n{read_first}")),
            "{relay}"
        );
        assert!(
            !releases_the_replaced_buffer(&format!("{relay}\n{read_last}")),
            "{relay}"
        );
    }
}

/// The struct, or what it carries, is handed to something that outlives the function.
#[test]
fn test_literal_view_that_leaves_keeps_the_buffer() {
    let users = [
        "fn job(h : Holder) : i32[] { let p = h.pack(); return p.cells; }",
        "fn job(h : Holder) : i32[] { let p = h.pack(); let cells = p.cells; return cells; }",
        "fn job(h : Holder) : i32 { let all = [h.pack()]; return all[0].cells[0]; }",
        "class Keeper { pub pack : Pack; Keeper(h : Holder) { self.pack = h.pack(); } }",
    ];
    for user in users {
        assert!(!releases_the_replaced_buffer(user), "{user}");
    }
}
