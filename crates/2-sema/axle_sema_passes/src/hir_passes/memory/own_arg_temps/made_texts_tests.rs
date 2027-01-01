//! Which texts take a name, and that a name never changes what the operands before it read.

use axle_hir_core::naming;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::HirFunction;
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, walk_hir_function, HirVisit};

use crate::tests::{analyze_code, count_stmts, user_fn};

const PRELUDE: &str = "fn part(n : i32) : string { sleep(1); return n.toString(); }\n";

/// `probe`, a function of `n : i32` whose body is `body`.
fn probe(body: &str) -> HirFunction {
    let source = format!(
        "{PRELUDE}fn probe(n : i32) : i32 {{ {body} }}\n\
         fn main() : i32 {{ return await spawn probe(1); }}"
    );
    let hir = analyze_code(&source).expect("the fixture compiles");
    user_fn(&hir, "probe").clone()
}

fn temporaries(f: &HirFunction) -> Vec<bool> {
    f.locals
        .iter()
        .filter(|local| local.name == naming::string_temp_name(local.id))
        .map(|local| local.owns_ffi_string)
        .collect()
}

#[test]
fn test_made_texts_an_awaited_string_is_named_and_freed() {
    for body in [
        "return (await spawn part(n)).length;",
        "return n + (await spawn part(n)).length;",
        "if ((await spawn part(n)).length > 3) { return 1; } return 0;",
        "let f : Future<string> = spawn part(n); return (await f).length;",
    ] {
        assert_eq!(temporaries(&probe(body)), [true], "{body}");
    }
}

#[test]
fn test_made_texts_a_timed_wait_is_named_and_freed() {
    let timed = "try { return (await (spawn part(n)).timeout(500)).length; }
        catch e : TimeoutException { return 0; }";
    assert_eq!(temporaries(&probe(timed)), [true]);
}

#[test]
fn test_made_texts_two_awaited_strings_have_a_name_each() {
    let both = "return (await spawn part(n)).length + (await spawn part(n + 1)).length;";
    assert_eq!(temporaries(&probe(both)), [true, true]);
}

/// The binding is the name: a second one would free the buffer twice.
#[test]
fn test_made_texts_an_awaited_string_already_bound_gains_no_name() {
    let bound = "let t : string = await spawn part(n); return t.length;";
    assert!(temporaries(&probe(bound)).is_empty());
}

/// The arm not taken must not wait: its string is named where it is awaited.
#[test]
fn test_made_texts_an_await_in_a_ternary_arm_is_named_there() {
    let chosen = "return n > 0 ? (await spawn part(n)).length : 0;";
    assert_eq!(temporaries(&probe(chosen)), [true]);
}

/// A task's result that is no string has nothing to free.
#[test]
fn test_made_texts_an_awaited_number_gains_no_name() {
    let number = "return n + await spawn twice(n); } fn twice(n : i32) : i32 { return n * 2;";
    assert!(temporaries(&probe(number)).is_empty());
}

const COUNTER: &str = "
class Counter {
    pub n : i32; pub name : string; pub numbers : i32[]; pub part : Part;
    Counter() { self.n = 5; self.name = \"five\"; self.numbers = [5]; self.part = new Part(); }
    pub fn bump(mut self) : string { self.n += 1; return \"b${self.n}\"; }
    pub fn next(mut self) : i32 { self.n += 1; return self.n; }
}
class Part { pub n : i32; Part() { self.n = 1; } }
fn both(n : i32, t : string) : i64 { return t.length + n as i64; }
fn texts(a : string, b : string) : i64 { return a.length + b.length; }
fn of_part(p : Part, t : string) : i64 { return t.length + p.n as i64; }
fn of_numbers(p : i32[], t : string) : i64 { return t.length + p.length; }
fn size(t : string) : i32 { return t.length as i32; }
fn main() : i32 { return 0; }
";

/// The body of `probe`, a function of `c : Counter`, printed.
fn rewritten(body: &str) -> HirFunction {
    let source = format!("{COUNTER}fn probe(mut c : Counter) : i64 {{ c.n = 5; {body} }}");
    let hir = analyze_code(&source).expect("the fixture compiles");
    user_fn(&hir, "probe").clone()
}

/// Which calls `body` makes, in the order the rewritten function evaluates them, with the
/// reads of a field of `c` among them.
fn evaluated(function: &HirFunction) -> Vec<String> {
    let mut order = Evaluated::default();
    walk_hir_function(&mut order, function);
    order.steps
}

/// The steps of a body, operands before the operation that reads them.
#[derive(Default)]
struct Evaluated {
    steps: Vec<String>,
}

impl HirVisit for Evaluated {
    fn visit_expr(&mut self, expr: &HirExpr) {
        walk_hir_expr(self, expr);
        if let HirExprKind::Field(read) = &expr.kind {
            self.steps.push(format!("read {}", read.index.index()));
        }
        if let HirExprKind::Call(call) = &expr.kind {
            self.steps.push(format!("call of {}", call.args.len()));
        }
    }
}

/// The place of `step` in `steps`.
fn place_of(step: &str, steps: &[String]) -> usize {
    let place = steps.iter().position(|taken| taken == step);
    place.unwrap_or_else(|| panic!("{step} is missing from {steps:?}"))
}

/// A number, a text, an array or an object is read before the text that changes it is made.
#[test]
fn test_made_texts_an_operand_is_read_before_the_text_written_after_it() {
    for (read, body) in [
        ("read 0", "return both(c.n, c.bump());"),
        ("read 1", "return texts(c.name, c.bump());"),
        ("read 2", "return of_numbers(c.numbers, c.bump());"),
        ("read 3", "return of_part(c.part, c.bump());"),
        ("read 0", "return c.n as i64 + c.bump().length;"),
        ("read 1", "return (c.name + c.bump()).length;"),
        ("read 1", "return c.name == c.bump() ? 1 : 0;"),
        ("read 1", "return \"${c.name}|${c.bump()}\".length;"),
        ("read 0", "return both(c.n, c.bump() + c.bump());"),
        ("read 0", "return both(c.n, c.n > 3 ? c.bump() : c.name);"),
    ] {
        let steps = evaluated(&rewritten(body));
        let (read, made) = (place_of(read, &steps), place_of("call of 1", &steps));
        assert!(read < made, "{body}: {steps:?}");
    }
}

/// Every text made on the way is named, and freed, wherever its name had to wait.
#[test]
fn test_made_texts_each_text_is_freed_behind_any_operand() {
    for (freed, body) in [
        (1, "return both(c.n, c.bump());"),
        (1, "return of_numbers(c.numbers, c.bump());"),
        (1, "return of_part(c.part, c.bump());"),
        (1, "return of_part(new Part(), c.bump());"),
        (2, "return texts(c.bump(), c.bump());"),
        (2, "return both(c.n, c.bump() + c.bump());"),
        (
            1,
            "let xs : i32[] = new i32[9]; xs[c.next()] = size(c.bump()); return 0;",
        ),
        (1, "let kept = [size(c.bump()), c.n]; return kept.length;"),
    ] {
        let named = temporaries(&rewritten(body));
        let released = named.iter().filter(|owned| **owned).count();
        assert!(released >= freed, "{body}: {named:?}");
    }
}

/// A text the statement hands to a receiver is that receiver's.
#[test]
fn test_made_texts_a_text_with_a_receiver_takes_no_name() {
    for body in [
        "let t = c.bump(); return t.length;",
        "c.name = c.bump(); return 0;",
        "var t = \"a\"; t = c.bump(); return t.length;",
    ] {
        assert!(temporaries(&rewritten(body)).is_empty(), "{body}");
    }
}

/// A condition asked at each turn makes its text at each turn.
#[test]
fn test_made_texts_a_loop_condition_keeps_its_text_inside() {
    let looped = rewritten("while (c.bump().length < 3) { c.n += 1; } return 0;");
    assert_eq!(temporaries(&looped), [true]);
    let ahead = looped
        .body
        .stmts
        .iter()
        .filter_map(HirStmt::as_variable_decl);
    assert_eq!(ahead.count(), 0, "nothing is made once ahead of the loop");
}

/// A text put in a literal is the literal's, wherever its name had to wait: the struct is as
/// new as its parts, and its caller releases it.
#[test]
fn test_made_texts_a_struct_keeps_the_text_named_in_it() {
    let source = "struct Label { part : Part; title : string; }
class Part { pub n : i32; Part() { self.n = 1; } }
fn label(n : i32) : Label { return Label { part: new Part(), title: \"t\" + n.toString() }; }
fn probe(n : i32) : i64 { let made = label(n); return made.title.length; }
fn main() : i32 { return 0; }";
    let hir = analyze_code(source).expect("the fixture compiles");
    let releases = count_stmts(&hir, "probe", |kind| {
        matches!(kind, HirStmtKind::StackDtor { .. })
    });
    assert_eq!(releases, 1);
}

/// A word access looks for its buffer once its arguments are evaluated, so the buffer takes
/// no name before them.
#[test]
fn test_word_access_reads_its_buffer_after_its_arguments() {
    let source = "class Bytes {
    pub data : u8[];
    Bytes() { self.data = new u8[4]; }
    fn swap(mut self) : u32 { self.data = new u8[4]; return 7 as u32; }
    pub fn write(mut self) : void { setU32BE(self.data, 0, self.swap()); }
}
fn main() : i32 { var b = new Bytes(); b.write(); return 0; }";
    let hir = analyze_code(source).expect("the fixture compiles");
    assert!(user_fn(&hir, "Bytes.write").locals.is_empty());
}
