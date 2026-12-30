//! The call site mirrors the parameter's contract: `mut x` for a `mut`
//! parameter, `own x` for an `own` one, and nothing for a parameter that reads.
//!
//! Every fixture is real source through the whole front end. The program that
//! runs the accepted cells is
//! `tests/samples/compile_pass/ownership/call_site_grants_mirror_the_parameter.axle`.

use super::analyze_code;
use crate::error::ErrorCode;

const POINT: &str = "struct Point { pub x : i32; pub y : i32; }
fn reset(mut p : Point) : void { p.x = 0; }
fn read(p : Point) : i32 { return p.x; }
";

const CELL: &str = "class Cell {
    pub v : i32;
    Cell(v : i32) { self.v = v; }
    pub fn bump(mut self) : void { self.v = self.v + 1; }
    pub fn finish(own self) : i32 { return self.v; }
}
fn bump(mut c : Cell) : void { c.v = c.v + 1; }
fn keep(own c : Cell) : i32 { return c.v; }
fn peek(c : Cell) : i32 { return c.v; }
";

const ARRAYS: &str = "fn fill(mut xs : i32[]) : void { xs[0] = 7; }
fn keep_array(own xs : i32[]) : i32 { return xs[0]; }
fn peek_array(xs : i32[]) : i32 { return xs[0]; }
";

fn codes_of(source: &str) -> Vec<ErrorCode> {
    analyze_code(source)
        .err()
        .unwrap_or_default()
        .iter()
        .map(|e| e.code)
        .collect()
}

fn main_of(prelude: &str, body: &str) -> String {
    format!("{prelude}fn main() : i32 {{ {body} }}")
}

// ── a `mut` parameter ────────────────────────────────────────────────────

#[test]
fn test_mut_struct_parameter_given_a_bare_place_is_e0798() {
    let source = main_of(POINT, "var p = Point { x: 1, y: 2 }; reset(p); return p.x;");
    assert_eq!(codes_of(&source), vec![ErrorCode::E0798]);
}

#[test]
fn test_mut_struct_parameter_given_mut_is_accepted() {
    let source = main_of(
        POINT,
        "var p = Point { x: 1, y: 2 }; reset(mut p); return p.x;",
    );
    assert_eq!(codes_of(&source), Vec::new());
}

#[test]
fn test_mut_object_parameter_given_a_bare_place_is_e0798() {
    let source = main_of(CELL, "var c = new Cell(1); bump(c); return c.v;");
    assert_eq!(codes_of(&source), vec![ErrorCode::E0798]);
}

#[test]
fn test_mut_object_parameter_given_mut_is_accepted() {
    let source = main_of(CELL, "var c = new Cell(1); bump(mut c); return c.v;");
    assert_eq!(codes_of(&source), Vec::new());
}

#[test]
fn test_mut_array_parameter_given_a_bare_place_is_e0798() {
    let source = main_of(ARRAYS, "var xs = new i32[2]; fill(xs); return xs[0];");
    assert_eq!(codes_of(&source), vec![ErrorCode::E0798]);
}

#[test]
fn test_mut_array_parameter_given_mut_is_accepted() {
    let source = main_of(ARRAYS, "var xs = new i32[2]; fill(mut xs); return xs[0];");
    assert_eq!(codes_of(&source), Vec::new());
}

#[test]
fn test_mut_parameter_given_own_is_refused_as_not_claimed() {
    let source = main_of(CELL, "var c = new Cell(1); bump(own c); return 0;");
    assert_eq!(codes_of(&source), vec![ErrorCode::E0795]);
}

#[test]
fn test_mut_parameter_given_a_struct_own_gesture_is_refused_as_not_claimed() {
    let source = main_of(
        POINT,
        "var p = Point { x: 1, y: 2 }; reset(own p); return 0;",
    );
    assert_eq!(codes_of(&source), vec![ErrorCode::E0795]);
}

#[test]
fn test_mut_parameter_given_a_struct_literal_needs_and_takes_no_marker() {
    let source = main_of(POINT, "reset(Point { x: 1, y: 2 }); return 0;");
    assert_eq!(codes_of(&source), Vec::new());
}

#[test]
fn test_mut_written_over_a_temporary_is_refused() {
    let source = main_of(POINT, "reset(mut Point { x: 1, y: 2 }); return 0;");
    assert_eq!(codes_of(&source), vec![ErrorCode::E0795]);
}

#[test]
fn test_mut_given_to_a_field_of_a_local_is_accepted() {
    let source = format!(
        "{CELL}struct Holder {{ pub cell : Cell; }}
fn main() : i32 {{ var h = Holder {{ cell: new Cell(1) }}; bump(mut h.cell); return h.cell.v; }}"
    );
    assert_eq!(codes_of(&source), Vec::new());
}

// ── an `own` parameter ───────────────────────────────────────────────────

#[test]
fn test_own_object_parameter_given_a_bare_place_is_e0798() {
    let source = main_of(CELL, "let c = new Cell(1); return keep(c);");
    assert_eq!(codes_of(&source), vec![ErrorCode::E0798]);
}

#[test]
fn test_own_object_parameter_given_own_is_accepted() {
    let source = main_of(CELL, "let c = new Cell(1); return keep(own c);");
    assert_eq!(codes_of(&source), Vec::new());
}

#[test]
fn test_own_array_parameter_given_a_bare_place_is_e0798() {
    let source = main_of(ARRAYS, "let xs = new i32[2]; return keep_array(xs);");
    assert_eq!(codes_of(&source), vec![ErrorCode::E0798]);
}

#[test]
fn test_own_array_parameter_given_own_is_accepted() {
    let source = main_of(ARRAYS, "let xs = new i32[2]; return keep_array(own xs);");
    assert_eq!(codes_of(&source), Vec::new());
}

#[test]
fn test_own_parameter_given_mut_is_refused_as_not_claimed() {
    let source = main_of(CELL, "var c = new Cell(1); return keep(mut c);");
    assert_eq!(codes_of(&source), vec![ErrorCode::E0795]);
}

#[test]
fn test_own_parameter_given_a_fresh_object_needs_and_takes_no_marker() {
    let source = main_of(CELL, "return keep(new Cell(1));");
    assert_eq!(codes_of(&source), Vec::new());
}

#[test]
fn test_own_written_over_a_fresh_object_is_refused() {
    let source = main_of(CELL, "return keep(own new Cell(1));");
    assert_eq!(codes_of(&source), vec![ErrorCode::E0795]);
}

#[test]
fn test_own_parameter_given_a_struct_holding_a_buffer_still_asks_the_struct_gesture() {
    let source = "struct Buf { pub buf : i32[]; pub n : i32; }
fn keep_buf(own b : Buf) : i32 { return b.n; }
fn main() : i32 { let a = Buf { buf: new i32[1], n: 1 }; return keep_buf(a); }";
    assert_eq!(codes_of(source), vec![ErrorCode::E0794]);
}

#[test]
fn test_own_parameter_given_a_struct_holding_a_buffer_takes_own() {
    let source = "struct Buf { pub buf : i32[]; pub n : i32; }
fn keep_buf(own b : Buf) : i32 { return b.n; }
fn main() : i32 { let a = Buf { buf: new i32[1], n: 1 }; return keep_buf(own a); }";
    assert_eq!(codes_of(source), Vec::new());
}

#[test]
fn test_own_parameter_of_a_number_takes_no_marker() {
    let source = "fn take(own n : i32) : i32 { return n; }
fn main() : i32 { let n = 4; return take(n); }";
    assert_eq!(codes_of(source), Vec::new());
}

#[test]
fn test_own_trait_parameter_given_a_number_takes_no_marker() {
    let source = "trait D { fn d(self) : i32; }
impl D for i32 { fn d(self) : i32 { return 5; } }
fn take(own x : D) : i32 { return x.d(); }
fn main() : i32 { let n = 4; return take(n); }";
    assert_eq!(codes_of(source), Vec::new());
}

#[test]
fn test_own_written_over_a_number_is_refused() {
    let source = "fn take(own n : i32) : i32 { return n; }
fn main() : i32 { let n = 4; return take(own n); }";
    assert_eq!(codes_of(source), vec![ErrorCode::E0795]);
}

// ── a parameter that only reads ──────────────────────────────────────────

#[test]
fn test_read_parameter_given_a_bare_place_is_accepted() {
    let source = main_of(CELL, "let c = new Cell(1); return peek(c);");
    assert_eq!(codes_of(&source), Vec::new());
}

#[test]
fn test_read_parameter_given_mut_is_refused_as_not_claimed() {
    let source = main_of(CELL, "var c = new Cell(1); return peek(mut c);");
    assert_eq!(codes_of(&source), vec![ErrorCode::E0795]);
}

#[test]
fn test_read_parameter_given_own_is_refused_as_not_claimed() {
    let source = main_of(CELL, "let c = new Cell(1); return peek(own c);");
    assert_eq!(codes_of(&source), vec![ErrorCode::E0795]);
}

#[test]
fn test_read_struct_parameter_given_mut_is_refused_as_not_claimed() {
    let source = main_of(POINT, "var p = Point { x: 1, y: 2 }; return read(mut p);");
    assert_eq!(codes_of(&source), vec![ErrorCode::E0795]);
}

// ── receivers stay implicit ──────────────────────────────────────────────

#[test]
fn test_mut_and_own_receivers_take_no_marker() {
    let source = main_of(CELL, "var c = new Cell(1); c.bump(); return c.finish();");
    assert_eq!(codes_of(&source), Vec::new());
}

// ── every call that resolves to a declared signature ─────────────────────

#[test]
fn test_method_argument_is_held_to_its_parameter() {
    let source = format!(
        "{CELL}class Bin {{
    pub n : i32;
    Bin() {{ self.n = 0; }}
    pub fn put(mut self, own c : Cell) : void {{ self.n = self.n + c.v; }}
}}
fn main() : i32 {{ let bin = new Bin(); let c = new Cell(1); bin.put(c); return bin.n; }}"
    );
    assert_eq!(codes_of(&source), vec![ErrorCode::E0798]);
}

#[test]
fn test_method_argument_given_own_is_accepted() {
    let source = format!(
        "{CELL}class Bin {{
    pub n : i32;
    Bin() {{ self.n = 0; }}
    pub fn put(mut self, own c : Cell) : void {{ self.n = self.n + c.v; }}
}}
fn main() : i32 {{ let bin = new Bin(); let c = new Cell(1); bin.put(own c); return bin.n; }}"
    );
    assert_eq!(codes_of(&source), Vec::new());
}

#[test]
fn test_static_method_argument_is_held_to_its_parameter() {
    let source = format!(
        "{CELL}class Maker {{
    pub static fn consume(own c : Cell) : i32 {{ return c.v; }}
}}
fn main() : i32 {{ let c = new Cell(1); return Maker::consume(c); }}"
    );
    assert_eq!(codes_of(&source), vec![ErrorCode::E0798]);
}

#[test]
fn test_constructor_argument_is_held_to_its_parameter() {
    let source = format!(
        "{CELL}class Holder {{
    pub cell : Cell;
    Holder(own c : Cell) {{ self.cell = c; }}
}}
fn main() : i32 {{ let c = new Cell(1); let h = new Holder(c); return h.cell.v; }}"
    );
    assert_eq!(codes_of(&source), vec![ErrorCode::E0798]);
}

#[test]
fn test_constructor_argument_given_own_is_accepted() {
    let source = format!(
        "{CELL}class Holder {{
    pub cell : Cell;
    Holder(own c : Cell) {{ self.cell = c; }}
}}
fn main() : i32 {{ let c = new Cell(1); let h = new Holder(own c); return h.cell.v; }}"
    );
    assert_eq!(codes_of(&source), Vec::new());
}

// ── a marker outside an argument list ────────────────────────────────────

const SUPER_KEEPER: &str = "class Cell {
    pub v : i32;
    Cell(v : i32) { self.v = v; }
}
class Base {
    pub n : i32;
    Base(mut c : Cell) { c.v = 2; self.n = c.v; }
}
class Derived extends Base {
";

#[test]
fn test_super_argument_is_held_to_its_parameter() {
    let source = format!(
        "{SUPER_KEEPER}    Derived(mut c : Cell) {{ super(c); }}
}}
fn main() : i32 {{ return 0; }}"
    );
    assert_eq!(codes_of(&source), vec![ErrorCode::E0798]);
}

#[test]
fn test_super_argument_given_mut_is_accepted() {
    let source = format!(
        "{SUPER_KEEPER}    Derived(mut c : Cell) {{ super(mut c); }}
}}
fn main() : i32 {{ return 0; }}"
    );
    assert_eq!(codes_of(&source), Vec::new());
}

#[test]
fn test_own_of_an_object_outside_a_call_is_refused() {
    let source = main_of(CELL, "let c = new Cell(1); let d = own c; return d.v;");
    assert_eq!(codes_of(&source), vec![ErrorCode::E0795]);
}

#[test]
fn test_mut_outside_a_call_is_refused() {
    let source = main_of(CELL, "var c = new Cell(1); let d = mut c; return 0;");
    assert_eq!(codes_of(&source), vec![ErrorCode::E0795]);
}

/// The test against `null` narrows the parameter, and the store still goes through it.
#[test]
fn test_mut_nullable_parameter_written_once_tested_is_accepted() {
    let bodies = [
        "if (c != null) { c.v = 1; }",
        "if (c == null) { return; } c.v = 1;",
        "if (c != null) { c.bump(); }",
        "if (c != null) { bump(mut c); }",
        "while (c != null && c.v < 9) { c.v = c.v + 1; }",
        "if (c == null || c.v > 9) { return; } c.v = 1;",
        "let k = c != null; if (k && c != null) { c.v += 1; }",
    ];
    for body in bodies {
        let source = format!(
            "{CELL}fn put(mut c : Cell | null) : void {{ {body} }}
fn main() : i32 {{ var c : Cell | null = new Cell(2); put(mut c); return 0; }}"
        );
        assert_eq!(codes_of(&source), Vec::new(), "{body}");
    }
}

/// The same parameter is held to its contract both ways.
#[test]
fn test_nullable_parameter_is_held_to_its_mut() {
    let written_without_mut = format!(
        "{CELL}fn put(c : Cell | null) : void {{ if (c != null) {{ c.v = 1; }} }}
fn main() : i32 {{ return 0; }}"
    );
    assert_eq!(codes_of(&written_without_mut), vec![ErrorCode::E0283]);
    let only_read = format!(
        "{CELL}fn look(mut c : Cell | null) : i32 {{ if (c != null) {{ return c.v; }} return 0; }}
fn main() : i32 {{ return 0; }}"
    );
    assert_eq!(codes_of(&only_read), vec![ErrorCode::E0281]);
}
