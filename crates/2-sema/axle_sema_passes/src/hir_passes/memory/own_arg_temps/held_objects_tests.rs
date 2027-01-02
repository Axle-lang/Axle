//! Which looks at a stored object get a name, asked of programs.

use axle_hir_core::naming::OWN_TEMP_PREFIX;

use crate::tests;

/// `h.replace(n)` frees what `h.part` held. Each function loops, so no inliner takes the
/// call away.
const PROGRAM: &str = "class Part {
    pub v : i64; pub text : string; pub inner : Part | null;
    Part(v : i64) { self.v = v; self.text = \"t\"; self.inner = null; }
    pub fn me(self) : Part { turns(self.v); return self; }
    pub fn plus(self, n : i64) : i64 { return turns(self.v) + n; }
}
struct Pack { part : Part; k : i64; }
struct Point { x : i64; y : i64; }
struct Row { numbers : i64[]; }
enum Slot { Empty, Full(Part) }
class Holder {
    pub part : Part; pub maybe : Part | null; pub parts : Part[]; pub names : string[];
    pub pack : Pack; pub point : Point; pub slot : Slot; pub shared : Shared<Part>; pub text : string;
    pub numbers : i64[]; pub row : Row; pub maybe_numbers : i64[] | null;
    Holder() {
        self.part = new Part(1); self.maybe = null; self.parts = [new Part(2)]; self.names = [\"n\"];
        self.pack = Pack { part: new Part(3), k: 1 }; self.point = Point { x: 1, y: 2 };
        self.slot = Slot::Empty; self.shared = share new Part(4); self.text = \"t\";
        self.numbers = [1]; self.row = Row { numbers: [1] }; self.maybe_numbers = null;
    }
    pub fn replace(mut self, v : i64) : i64 { self.part = new Part(turns(v)); return v; }
    pub fn renumber(mut self, v : i64) : i64 { self.numbers = [turns(v)]; return v; }
    pub fn rename(mut self, v : i64) : i64 { self.text = \"${turns(v)}\"; return v; }
    pub fn renamed(mut self, v : i64) : string { self.rename(v); return \"!\"; }
    pub fn recount(mut self, v : i64) : i64 { self.point = Point { x: turns(v), y: v }; return v; }
    pub fn view(self) : i64[] { turns(1); return self.numbers; }
    pub fn count(self) : i64 { return turns(self.part.v); }
    pub fn look(self) : Part { turns(1); return self.part; }
    pub fn made(self) : Part { return new Part(turns(5)); }
}
trait Acts { fn act(self) : i64; }
fn turns(n : i64) : i64 { var k : i64 = 0; while (k < n) { k = k + 1; } return k; }
fn join(p : Part, n : i64) : i64 { return turns(p.v) + n; }
fn both(p : Part, q : Part, n : i64) : i64 { return turns(p.v + q.v) + n; }
fn keep(own p : Part, n : i64) : i64 { return turns(p.v) + n; }
fn of_maybe(p : Part | null, n : i64) : i64 { return turns(p?.v ?? 0) + n; }
fn of_parts(p : Part[], n : i64) : i64 { return turns(p[0].v) + n; }
fn of_names(p : string[], n : i64) : i64 { return turns(p.length) + n; }
fn of_pack(p : Pack, n : i64) : i64 { return turns(p.k) + n; }
fn of_point(p : Point, n : i64) : i64 { return turns(p.x) + n; }
fn of_slot(p : Slot, n : i64) : i64 { return turns(1) + n; }
fn of_shared(p : Shared<Part>, n : i64) : i64 { return turns(p.v) + n; }
fn of_text(p : string, n : i64) : i64 { return turns(p.length) + n; }
fn of_numbers(p : i64[], n : i64) : i64 { return turns(p[0]) + n; }
fn of_row(p : Row, n : i64) : i64 { return turns(p.numbers[0]) + n; }
fn of_maybe_numbers(p : i64[] | null, n : i64) : i64 { return turns(p?.length ?? 0) + n; }
fn own_name(n : i64) : i64 { var text = \"a\"; text = \"${turns(n)}\"; return text.length; }
fn with(n : i64, p : Part) : i64 { return turns(p.v) + n; }
fn swapping(mut h : Holder, p : Part) : i64 { h.replace(3); return p.v; }
";

/// How many temporaries the pass gave `caller`, whose body is `body`.
fn names_in(body: &str) -> usize {
    let source =
        format!("{PROGRAM}fn caller(mut h : Holder, p : Part, acts : Acts) : i64 {{ {body} }}\n");
    let program = tests::analyze_code_uninlined(&source);
    let locals = &tests::user_fn(&program, "caller").locals;
    let named = locals
        .iter()
        .filter(|l| l.name.starts_with(OWN_TEMP_PREFIX));
    named.count()
}

#[track_caller]
fn assert_named(count: usize, body: &str) {
    assert_eq!(names_in(body), count, "{body}");
}

#[test]
fn test_held_objects_names_each_kind_of_object_read_out_of_a_field() {
    for body in [
        "return join(h.part, h.replace(8));",
        "return of_maybe(h.maybe, h.replace(8));",
        "return of_parts(h.parts, h.replace(8));",
        "return of_names(h.names, h.replace(8));",
        "return of_pack(h.pack, h.replace(8));",
        "return of_slot(h.slot, h.replace(8));",
        "return join(h.parts[0], h.replace(8));",
        "return join(h.pack.part, h.replace(8));",
        "return h.part.plus(h.replace(8));",
    ] {
        assert_named(1, body);
    }
}

/// A call that hands back what its receiver or its argument holds is a look as well.
#[test]
fn test_held_objects_names_what_an_accessor_hands_back() {
    assert_named(1, "return join(h.look(), h.replace(8));");
    assert_named(1, "return join(h.part.me(), h.replace(8));");
}

/// One arm reading a place is enough: which arm runs is not known.
#[test]
fn test_held_objects_names_a_choice_one_arm_of_which_is_stored() {
    assert_named(1, "return join(h.point.x > 0 ? h.part : p, h.replace(8));");
}

/// The release may hide deeper than the next operand.
#[test]
fn test_held_objects_counts_every_operand_after() {
    assert_named(1, "return both(h.part, p, h.replace(8));");
    assert_named(1, "return join(h.part, 1 + h.replace(8) * 2);");
    assert_named(1, "return join(h.part, h.point.x > 0 ? h.replace(8) : 1);");
    assert_named(2, "return both(h.part, h.look(), h.replace(8));");
    assert_named(2, "return join(h.part, join(h.part, h.replace(8)));");
}

/// Nobody can say what the call runs.
#[test]
fn test_held_objects_names_a_look_before_a_call_it_cannot_read() {
    assert_named(1, "h.replace(1); return join(h.part, acts.act());");
}

/// The object made behind the look keeps its place, and so does the look behind it.
#[test]
fn test_held_objects_names_a_look_behind_an_operand_that_stays() {
    assert_named(2, "return both(h.made(), h.look(), h.replace(8));");
}

/// Nothing evaluated after the look releases an object.
#[test]
fn test_held_objects_leaves_a_look_nothing_releases() {
    for body in [
        "h.replace(1); return join(h.part, 8);",
        "h.replace(1); return join(h.part, h.count());",
        "return with(h.replace(8), h.part);",
        "return h.replace(8) + join(h.part, 1);",
    ] {
        assert_named(0, body);
    }
}

/// An array of numbers and a text hold no object, and are freed by the store over them.
#[test]
fn test_held_objects_names_an_array_or_a_text_a_later_operand_replaces() {
    for body in [
        "return of_numbers(h.numbers, h.renumber(8));",
        "return of_numbers(h.view(), h.renumber(8));",
        "return of_numbers(h.row.numbers, h.renumber(8));",
        "return of_maybe_numbers(h.maybe_numbers, h.renumber(8));",
        "return of_row(h.row, h.renumber(8));",
        "return of_text(h.text, h.rename(8));",
        "return of_text(h.names[0], h.rename(8));",
        "return h.numbers[h.renumber(8)];",
        "return h.text == h.renamed(8) ? 1 : 0;",
    ] {
        assert_named(1, body);
    }
}

/// The parts of a concatenation are all evaluated before they are joined.
#[test]
fn test_held_objects_names_a_text_joined_to_one_that_replaces_it() {
    assert_named(1, "return (h.text + h.renamed(8)).length;");
    assert_named(1, "return \"${h.text}|${h.rename(8)}\".length;");
    assert_named(2, "return (h.text + h.names[0] + h.renamed(8)).length;");
    assert_named(0, "h.rename(1); return (h.renamed(8) + h.text).length;");
    assert_named(0, "h.rename(1); return (h.text + h.names[0]).length;");
}

/// A number, plain data and a name of the callee's own free nothing another place holds.
#[test]
fn test_held_objects_leaves_a_look_when_only_numbers_or_names_are_written() {
    for body in [
        "return of_numbers(h.numbers, h.recount(8));",
        "return of_text(h.text, h.recount(8));",
        "h.rename(1); return of_text(h.text, own_name(8));",
        "return join(h.part, h.recount(8));",
    ] {
        assert_named(0, body);
    }
}

/// A name already looks at the object, and a number or plain data is copied.
#[test]
fn test_held_objects_leaves_what_is_no_look() {
    for body in [
        "return join(p, h.replace(8));",
        "let q = h.part; return join(q, h.replace(8));",
        "return h.part.v + h.replace(8);",
        "return of_point(h.point, h.replace(8));",
    ] {
        assert_named(0, body);
    }
}

/// The callee stores over the field itself, and its own parameter shows it the look.
#[test]
fn test_held_objects_leaves_a_release_the_callee_does_itself() {
    assert_named(0, "return swapping(mut h, h.part);");
}

/// A counted handle is held by its count, under one name.
#[test]
fn test_held_objects_leaves_a_counted_handle_to_its_count() {
    assert_named(1, "return of_shared(h.shared, h.replace(8));");
}

/// The operands of a condition and of an arm are asked where they stand.
#[test]
fn test_held_objects_follows_a_look_on_one_path_or_on_each_turn() {
    assert_named(1, "return h.point.x > 0 ? join(h.part, h.replace(8)) : 0;");
    assert_named(
        1,
        "var k : i64 = 0; while (join(h.part, h.replace(8)) > k) { k += 1; } return k;",
    );
}
