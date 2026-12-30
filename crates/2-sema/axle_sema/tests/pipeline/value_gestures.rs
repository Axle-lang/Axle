//! `copy a` and `own a`: what each lowers to, and which lines owe one.
//!
//! Every fixture is real source through the whole front end. The programs that
//! run the two gestures and count their allocations are
//! `tests/samples/compile_pass/structs/copy_then_replace_field_keeps_the_source_readable.axle`
//! and `own_hands_a_struct_to_a_new_name.axle`.

use axle_ast::declaration::OwnershipKind;
use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::stmt::HirStmtKind;
use axle_hir::visitor::{walk_hir_expr, HirVisit};

use super::{analyze_code, analyze_code_uninlined, user_fn};
use crate::error::ErrorCode;

const BUF: &str = "struct Buf { pub buf : i32[]; pub n : i32; }\n";

/// The functions `function`'s body calls directly, in source order.
fn callees_of<'p>(program: &'p HirProgram, function: &str) -> Vec<&'p HirFunction> {
    struct Calls {
        found: Vec<axle_hir_core::ids::FunctionId>,
    }
    impl HirVisit for Calls {
        fn visit_expr(&mut self, e: &HirExpr) {
            if let HirExprKind::Call(call) = &e.kind {
                if let HirCallTarget::Function(id) = call.target {
                    self.found.push(id);
                }
            }
            walk_hir_expr(self, e);
        }
    }
    let mut calls = Calls { found: Vec::new() };
    calls.visit_block(&user_fn(program, function).body);
    calls
        .found
        .into_iter()
        .map(|id| program.function(id))
        .collect()
}

/// The value a synthesised function returns. A producer the lowering parks in
/// a temporary sits in a `let` ahead of the `return`.
fn returned_value(function: &HirFunction) -> &HirExpr {
    match function.body.stmts.last().map(|s| &s.kind) {
        Some(HirStmtKind::Return(Some(value))) => value,
        other => panic!("expected a body ending in `return <value>;`, got {other:?}"),
    }
}

/// `true` when `function`'s body clones a string anywhere.
fn clones_a_string(function: &HirFunction) -> bool {
    struct Clones {
        found: bool,
    }
    impl HirVisit for Clones {
        fn visit_expr(&mut self, e: &HirExpr) {
            if let HirExprKind::Call(call) = &e.kind {
                self.found |= call.target.is_string_clone();
            }
            walk_hir_expr(self, e);
        }
    }
    let mut clones = Clones { found: false };
    clones.visit_block(&function.body);
    clones.found
}

fn codes_of(source: &str) -> Vec<ErrorCode> {
    analyze_code(source)
        .err()
        .unwrap_or_default()
        .iter()
        .map(|e| e.code)
        .collect()
}

#[test]
fn test_copy_of_a_struct_calls_a_function_that_builds_a_fresh_literal() {
    let source = format!(
        "{BUF}fn main() : i32 {{ let a = Buf {{ buf: [1, 2], n: 1 }}; let b = copy a; return b.n - a.n; }}"
    );
    let program = analyze_code_uninlined(&source);
    let callees = callees_of(&program, "main");
    let [copy] = callees.as_slice() else {
        panic!("`main` must call the copy and nothing else, got {callees:?}");
    };
    assert_eq!(copy.params.len(), 1);
    assert_eq!(copy.params[0].ownership, OwnershipKind::Borrowed);
    let HirExprKind::StructInit(literal) = &returned_value(copy).kind else {
        panic!("a copy returns a literal");
    };
    assert!(
        matches!(
            literal.fields[0].value.kind,
            HirExprKind::ArrayConcat { .. }
        ),
        "the array field must be a buffer of its own, got {:?}",
        literal.fields[0].value.kind
    );
    assert!(
        matches!(literal.fields[1].value.kind, HirExprKind::Field(_)),
        "the number field is read as it is"
    );
}

#[test]
fn test_copy_of_a_struct_clones_its_string() {
    let source = "struct Named { pub name : string; pub buf : i32[]; }
fn main() : i32 { let a = Named { name: \"n\", buf: [1] }; let b = copy a; return b.buf[0] - a.buf[0]; }";
    let program = analyze_code_uninlined(source);
    let callees = callees_of(&program, "main");
    let copy = callees.first().expect("`main` calls the copy");
    assert!(
        clones_a_string(copy),
        "the copy must own its string, got {:?}",
        copy.body
    );
}

#[test]
fn test_own_of_a_struct_calls_a_function_that_takes_and_returns_it() {
    let source = format!(
        "{BUF}fn main() : i32 {{ let a = Buf {{ buf: [1, 2], n: 1 }}; let b = own a; return b.n; }}"
    );
    let program = analyze_code_uninlined(&source);
    let callees = callees_of(&program, "main");
    let [transfer] = callees.as_slice() else {
        panic!("`main` must call the transfer and nothing else, got {callees:?}");
    };
    assert_eq!(transfer.params[0].ownership, OwnershipKind::Owned);
    assert!(matches!(
        returned_value(transfer).kind,
        HirExprKind::Param(id) if id == transfer.params[0].id
    ));
}

#[test]
fn test_copy_of_a_struct_declared_below_its_use_is_written_from_its_fields() {
    let source = "fn twice(a : Buf) : Buf { return copy a; }\n\
                  struct Buf { pub buf : i32[]; pub n : i32; }";
    let program = analyze_code_uninlined(source);
    let callees = callees_of(&program, "twice");
    let copy = callees.first().expect("`twice` calls the copy");
    let HirExprKind::StructInit(literal) = &returned_value(copy).kind else {
        panic!("a copy returns a literal");
    };
    assert_eq!(literal.fields.len(), 2);
}

#[test]
fn test_let_of_a_struct_holding_a_buffer_is_refused() {
    let source = format!(
        "{BUF}fn main() : i32 {{ let a = Buf {{ buf: [1], n: 1 }}; let b = a; return b.n - a.n; }}"
    );
    assert_eq!(codes_of(&source), vec![ErrorCode::E0794]);
}

#[test]
fn test_let_of_a_struct_declared_below_its_use_is_still_refused() {
    // No field of `b` is read: a field of a struct declared further down is
    // not found, and that refusal is not this test's subject.
    let source = "fn second(a : Buf) : i32 { let b = a; return 0; }\n\
                  struct Buf { pub buf : i32[]; pub n : i32; }";
    assert_eq!(codes_of(source), vec![ErrorCode::E0794]);
}

#[test]
fn test_let_of_a_plain_data_struct_is_an_implicit_copy() {
    let source = "struct P { pub x : i32; pub name : string; }
fn main() : i32 { let a = P { x: 1, name: \"n\" }; let b = a; return b.x - a.x; }";
    assert_eq!(codes_of(source), Vec::new());
}

#[test]
fn test_returning_a_local_struct_owes_no_gesture() {
    let source = format!("{BUF}fn make() : Buf {{ let b = Buf {{ buf: [1], n: 1 }}; return b; }}");
    assert_eq!(codes_of(&source), Vec::new());
}

/// The program around an inline `catch`: `make(fails)` returns a struct that holds a
/// buffer, or raises.
fn with_a_raising_maker(main: &str) -> String {
    format!(
        "{BUF}fn make(fails : bool) : Buf !Exception {{
    if (fails) {{ throw Exception(\"no buffer\"); }}
    return Buf {{ buf: [1], n: 1 }};
}}
{main}"
    )
}

/// The value sits in a variable the lowering made: the author has no name to give up,
/// so no line of theirs can answer the refusal.
#[test]
fn test_inline_catch_over_a_struct_holding_a_buffer_owes_no_gesture() {
    let bound = with_a_raising_maker(
        "fn main() : i32 { let b = make(true) catch _ { Buf { buf: [2], n: 2 }; }; return b.n; }",
    );
    let returned = with_a_raising_maker(
        "fn first() : Buf { return make(true) catch _ { Buf { buf: [2], n: 2 }; }; }",
    );

    assert_eq!(codes_of(&bound), Vec::new());
    assert_eq!(codes_of(&returned), Vec::new());
}

/// What the handler hands over is a value of the author: read bare it is named twice.
#[test]
fn test_inline_catch_answering_with_a_named_struct_owes_a_gesture() {
    let answering = |handler: &str| {
        codes_of(&with_a_raising_maker(&format!(
            "fn main() : i32 {{
    let kept = Buf {{ buf: [2], n: 2 }};
    let b = make(true) catch _ {{ {handler}; }};
    return b.n;
}}"
        )))
    };

    assert_eq!(answering("kept"), vec![ErrorCode::E0794]);
    assert_eq!(answering("copy kept"), Vec::new());
    assert_eq!(answering("own kept"), Vec::new());
}

/// The guarded expression reads a field: the object it was read from still names it.
#[test]
fn test_inline_catch_over_a_field_read_owes_a_gesture() {
    let source = format!(
        "{BUF}struct Outer {{ pub inner : Buf; }}
fn outer(fails : bool) : Outer !Exception {{
    if (fails) {{ throw Exception(\"no\"); }}
    return Outer {{ inner: Buf {{ buf: [1], n: 1 }} }};
}}
fn main() : i32 {{
    let b = outer(true).inner catch _ {{ Buf {{ buf: [2], n: 2 }}; }};
    return b.n;
}}"
    );

    assert_eq!(codes_of(&source), vec![ErrorCode::E0794]);
}

#[test]
fn test_for_of_over_structs_holding_a_buffer_owes_no_gesture() {
    let source = format!(
        "{BUF}fn sum(xs : Buf[]) : i32 {{ var t = 0; for (b of xs) {{ t = t + b.n; }} return t; }}"
    );
    assert_eq!(codes_of(&source), Vec::new());
}

#[test]
fn test_argument_to_an_own_parameter_owes_a_gesture() {
    let source = format!(
        "{BUF}fn keep(own b : Buf) : i32 {{ return b.n; }}
fn main() : i32 {{ let a = Buf {{ buf: [1], n: 1 }}; return keep(a); }}"
    );
    assert_eq!(codes_of(&source), vec![ErrorCode::E0794]);
}

#[test]
fn test_gesture_for_a_parameter_that_only_reads_is_refused() {
    let source = format!(
        "{BUF}fn total(b : Buf) : i32 {{ return b.n; }}
fn main() : i32 {{ let a = Buf {{ buf: [1], n: 1 }}; return total(own a); }}"
    );
    assert_eq!(codes_of(&source), vec![ErrorCode::E0795]);
}

#[test]
fn test_own_of_a_field_is_refused_once() {
    let source = format!(
        "{BUF}struct Outer {{ pub inner : Buf; }}
fn main() : i32 {{ let o = Outer {{ inner: Buf {{ buf: [1], n: 1 }} }}; let b = own o.inner; return b.n; }}"
    );
    assert_eq!(codes_of(&source), vec![ErrorCode::E0795]);
}

#[test]
fn test_copy_of_a_struct_holding_an_object_names_the_field() {
    let source = "class Cell { pub v : i32; Cell(v : i32) { self.v = v; } }
struct Holder { pub cell : Cell; }
fn main() : i32 { let h = Holder { cell: new Cell(1) }; let g = copy h; return g.cell.v; }";
    let errors = analyze_code(source).expect_err("an object has no duplicate");
    assert_eq!(errors.len(), 1);
    assert_eq!(errors[0].code, ErrorCode::E0796);
    assert!(
        errors[0].message.contains("`cell`"),
        "the refusal must name the field, got {}",
        errors[0].message
    );
}

const CLONEABLE_CELL: &str = "class Cell {
    pub v : i32;
    Cell(v : i32) { self.v = v; }
    pub fn clone(self) : Cell { return new Cell(self.v); }
}
struct Holder { pub cell : Cell; }
";

/// `true` when `function`'s body calls a method anywhere.
fn calls_a_method(function: &HirFunction) -> bool {
    struct Methods {
        found: bool,
    }
    impl HirVisit for Methods {
        fn visit_expr(&mut self, e: &HirExpr) {
            if let HirExprKind::Call(call) = &e.kind {
                self.found |= matches!(call.target, HirCallTarget::Method { .. });
            }
            walk_hir_expr(self, e);
        }
    }
    let mut methods = Methods { found: false };
    methods.visit_block(&function.body);
    methods.found
}

#[test]
fn test_copy_of_a_struct_holding_an_object_calls_its_clone() {
    let source = format!(
        "{CLONEABLE_CELL}fn main() : i32 {{ let h = Holder {{ cell: new Cell(1) }}; let g = copy h; return g.cell.v - h.cell.v; }}"
    );
    let program = analyze_code_uninlined(&source);
    let callees = callees_of(&program, "main");
    let copy = callees.first().expect("`main` calls the copy");
    assert!(
        calls_a_method(copy),
        "the copy must duplicate the object through its class, got {:?}",
        copy.body
    );
}

#[test]
fn test_copy_of_a_struct_holding_an_object_whose_clone_takes_an_argument_is_refused() {
    let source = "class Cell {
    pub v : i32;
    Cell(v : i32) { self.v = v; }
    pub fn clone(self, by : i32) : Cell { return new Cell(self.v + by); }
}
struct Holder { pub cell : Cell; }
fn main() : i32 { let h = Holder { cell: new Cell(1) }; let g = copy h; return g.cell.v; }";
    let errors = analyze_code(source).expect_err("a `clone` asking for more is not a copy");
    assert_eq!(errors.len(), 1);
    assert_eq!(errors[0].code, ErrorCode::E0796);
}

#[test]
fn test_copy_of_a_struct_holding_a_nullable_buffer_tests_for_null() {
    let source = "struct Opt { pub data : i32[] | null; }
fn main() : i32 { let a = Opt { data: [1] }; let b = copy a; return b.data == null ? 1 : 0; }";
    let program = analyze_code_uninlined(source);
    let callees = callees_of(&program, "main");
    let copy = callees.first().expect("`main` calls the copy");
    let HirExprKind::StructInit(literal) = &returned_value(copy).kind else {
        panic!("the copy returns a literal, got {:?}", copy.body);
    };
    assert!(
        matches!(literal.fields[0].value.kind, HirExprKind::Ternary(_)),
        "a nullable buffer is duplicated only when it is there, got {:?}",
        literal.fields[0].value.kind
    );
}

#[test]
fn test_copy_of_a_struct_holding_an_array_of_structs_calls_a_walk() {
    let source = format!(
        "{BUF}struct Pool {{ pub bufs : Buf[]; }}
fn main() : i32 {{ let p = Pool {{ bufs: [Buf {{ buf: [1], n: 1 }}] }}; let q = copy p; return (q.bufs.length - p.bufs.length) as i32; }}"
    );
    let program = analyze_code_uninlined(&source);
    let callees = callees_of(&program, "main");
    let copy = callees.first().expect("`main` calls the copy");
    let HirExprKind::StructInit(literal) = &returned_value(copy).kind else {
        panic!("the copy returns a literal, got {:?}", copy.body);
    };
    assert!(
        matches!(
            &literal.fields[0].value.kind,
            HirExprKind::Call(call) if matches!(call.target, HirCallTarget::Function(_))
        ),
        "an array of structs is duplicated by a function that walks it, got {:?}",
        literal.fields[0].value.kind
    );
}

#[test]
fn test_fixed_array_stored_into_a_dynamic_field_is_refused() {
    let source = format!(
        "{BUF}fn main() : i32 {{ let a = [7, 8]; let b = Buf {{ buf: a, n: 1 }}; return b.n; }}"
    );
    let errors = analyze_code(&source).expect_err("a fixed array is not a buffer");
    assert_eq!(errors.len(), 1);
    assert_eq!(errors[0].code, ErrorCode::E0001);
    assert!(
        errors[0].message.contains("i32[2]"),
        "the refusal must name the fixed array, got {}",
        errors[0].message
    );
}

#[test]
fn test_copy_of_a_struct_holding_strings_takes_a_buffer_of_its_own() {
    let source = "struct Names { pub names : string[]; }
fn main() : i32 { let a = Names { names: [\"x\", \"y\"] }; let b = copy a; return (b.names.length - a.names.length) as i32; }";
    let program = analyze_code_uninlined(source);
    let callees = callees_of(&program, "main");
    let copy = callees.first().expect("`main` calls the copy");
    let HirExprKind::StructInit(literal) = &returned_value(copy).kind else {
        panic!("the copy returns a literal, got {:?}", copy.body);
    };
    assert!(
        !matches!(literal.fields[0].value.kind, HirExprKind::Field(_)),
        "the array must not be the source's own buffer"
    );
}
