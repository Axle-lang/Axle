//! An array literal's elements reach the declared element type at its width.
//!
//! An untyped integer has no width of its own until a slot gives it one, and
//! the members of `[0, 1, 2]` are slots like any other. They were not lowered
//! into one: the literal took the first member's own type, so
//! `let a : i64[] = [0, 1, 2]` built an `i32[]` and the per-slot store wrote
//! four bytes into eight — refused as an IR-assembly breach, while the same
//! literal spelled `[0 as i64, 1 as i64, 2 as i64]` compiled.
//!
//! Written against `analyze_code` rather than a hand-built literal: what has
//! to carry the width is the real front end's output, and a hand-built one
//! would only prove the test agrees with the author's model of it.

use axle_hir_core::ty::{ArraySize, HirType};

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::HirProgram;
use axle_hir::stmt::HirStmtKind;

use crate::{analyze_code, analyze_code_recovering, analyze_code_uninlined};

/// The single `let`'s array-literal initialiser.
fn literal_of(source: &str) -> HirExpr {
    let hir = analyze_code(source).expect("fixture must analyse");
    let mut found = None;
    for f in &hir.functions {
        for s in &f.body.stmts {
            if let HirStmtKind::VariableDecl(d) = &s.kind {
                let Some(init) = &d.init else { continue };
                if matches!(
                    init.kind,
                    HirExprKind::ArrayInit(_) | HirExprKind::HeapArrayInit { .. }
                ) {
                    found = Some(init.clone());
                }
            }
        }
    }
    found.expect("the fixture declares one array literal in a `let`")
}

/// That literal's member expressions.
fn members_of(source: &str) -> Vec<HirExpr> {
    match literal_of(source).kind {
        HirExprKind::ArrayInit(members)
        | HirExprKind::HeapArrayInit {
            elements: members, ..
        } => members,
        other => panic!("not an array literal: {other:?}"),
    }
}

/// `fn main() { let a : <slot> = <literal>; }`.
fn decl(slot: &str, literal: &str) -> String {
    format!("fn main() : i32 {{ var a : {slot} = {literal}; return 0; }}")
}

/// The declared widths, with the literal a bare member of each takes.
fn widths() -> [(&'static str, HirType, &'static str); 10] {
    [
        ("i8", HirType::I8, "[0, 1, 2]"),
        ("i16", HirType::I16, "[0, 1, 2]"),
        ("i32", HirType::I32, "[0, 1, 2]"),
        ("i64", HirType::I64, "[0, 1, 2]"),
        ("u8", HirType::U8, "[0, 1, 2]"),
        ("u16", HirType::U16, "[0, 1, 2]"),
        ("u32", HirType::U32, "[0, 1, 2]"),
        ("u64", HirType::U64, "[0, 1, 2]"),
        ("f32", HirType::F32, "[0.0, 1.0, 2.0]"),
        ("f64", HirType::F64, "[0.0, 1.0, 2.0]"),
    ]
}

#[test]
fn test_a_declared_width_types_every_bare_member() {
    for (name, ty, literal) in widths() {
        for (i, m) in members_of(&decl(&format!("{name}[]"), literal))
            .iter()
            .enumerate()
        {
            assert_eq!(
                m.ty, ty,
                "member {i} of a `{name}[]` literal must carry `{name}`, not its own default width"
            );
        }
    }
}

#[test]
fn test_a_declared_width_is_the_array_element_type() {
    for (name, ty, literal) in widths() {
        assert_eq!(
            literal_of(&decl(&format!("{name}[]"), literal)).ty,
            HirType::Array {
                elem: Box::new(ty),
                size: ArraySize::Dynamic,
            },
            "a `{name}[]` literal is an array of `{name}`"
        );
    }
}

/// A fixed `T[N]` slot asks the same question — its store writes the same
/// width, and only the header the literal carries differs.
#[test]
fn test_a_fixed_size_slot_types_its_members_too() {
    for (name, ty, literal) in widths() {
        for m in members_of(&decl(&format!("{name}[3]"), literal)) {
            assert_eq!(
                m.ty, ty,
                "a member of a `{name}[3]` literal must carry `{name}`"
            );
        }
    }
}

/// The width comes from the slot, not from whichever member happens to carry
/// a cast. The cast in last position is the shape a rule reading only the
/// first member gets wrong.
#[test]
fn test_a_cast_member_does_not_decide_the_others() {
    for (name, ty, _) in widths() {
        if matches!(ty, HirType::F32 | HirType::F64) {
            continue;
        }
        for literal in [
            format!("[0 as {name}, 1, 2]"),
            format!("[0, 1, 2 as {name}]"),
            format!("[0, 1 as {name}, 2]"),
        ] {
            for (i, m) in members_of(&decl(&format!("{name}[]"), &literal))
                .iter()
                .enumerate()
            {
                assert_eq!(m.ty, ty, "member {i} of `{literal}` must carry `{name}`");
            }
        }
    }
}

/// A negative member reaches a signed lane through the same door: the sign is
/// a prefix operator in the AST, so a rule reaching only bare literals would
/// leave `[-1, -2]` at its own width.
#[test]
fn test_negative_members_reach_a_signed_lane() {
    for (name, ty) in [
        ("i8", HirType::I8),
        ("i16", HirType::I16),
        ("i64", HirType::I64),
    ] {
        for m in members_of(&decl(&format!("{name}[]"), "[-1, -2, -3]")) {
            assert_eq!(
                m.ty, ty,
                "a negative member of a `{name}[]` literal must carry `{name}`"
            );
        }
    }
}

/// With nothing declared the first member is still the answer, and a bare
/// integer is still `i32` — the declared-type rule must not have become the
/// only rule.
#[test]
fn test_an_unannotated_literal_still_infers_from_its_first_member() {
    for m in members_of("fn main() : i32 { var a = [1, 2, 3]; return 0; }") {
        assert_eq!(m.ty, HirType::I32);
    }
}

/// A member outside the declared width is refused *at that width*. Under the
/// inferred rule `256` was an `i32` that fit, and what the author wrote was
/// accepted here and rejected — or silently truncated — further down.
#[test]
fn test_a_member_out_of_the_declared_range_is_refused() {
    for (slot, literal, offender) in [
        ("u8[]", "[1, 256]", "256"),
        ("i8[]", "[1, 128]", "128"),
        ("u8[]", "[-1]", "-1"),
        ("u16[]", "[65536]", "65536"),
        ("u32[]", "[4294967296]", "4294967296"),
        ("i16[]", "[32768]", "32768"),
        ("u64[]", "[-1]", "-1"),
    ] {
        let (_, errors) = analyze_code_recovering(&decl(slot, literal));
        let rendered = errors
            .iter()
            .map(|e| e.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            rendered.contains(offender) && rendered.contains("out of range"),
            "`var a : {slot} = {literal}` must be refused at the declared width, got: {rendered}"
        );
    }
}

/// A member of another type entirely is refused against the **declared**
/// element type, which is what the diagnostic names: under the inferred rule
/// `["one", "two"]` in an `i64[]` reported an expected `i64` no member was.
#[test]
fn test_a_foreign_member_is_refused_against_the_declared_type() {
    for literal in ["[1, \"two\"]", "[\"one\", \"two\"]"] {
        let (_, errors) = analyze_code_recovering(&decl("i64[]", literal));
        let rendered = errors
            .iter()
            .map(|e| e.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            rendered.contains("the first is `i64`") && rendered.contains("this one is `string`"),
            "`{literal}` in an `i64[]` must name the declared type, got: {rendered}"
        );
    }
}

/// An empty literal takes the declared element type rather than `Unit`, which
/// is what puts it in the dynamic slot's own shape: a `Unit` element is not
/// heapable, so the empty literal stayed the headerless inline form in a slot
/// whose free and bounds check read a `[capacity|length]` header.
#[test]
fn test_an_empty_literal_takes_the_declared_element_type() {
    assert_eq!(
        literal_of(&decl("u64[]", "[]")).ty,
        HirType::Array {
            elem: Box::new(HirType::U64),
            size: ArraySize::Dynamic,
        }
    );
}

/// A call argument is a declared slot like any other, and an array literal
/// reaching one is built against it: the members at the parameter's element
/// width, the array in the shape the parameter holds. Lowered on its own it
/// was three `i32`s in a headerless inline array, which is neither — and the
/// call was refused for a mismatch the author never wrote.
#[test]
fn test_an_array_literal_argument_is_built_against_the_parameter() {
    for (name, ty, literal) in widths() {
        let source = format!(
            "fn take(v : {name}[]) : i32 {{ return 0; }}\n\
             fn main() : i32 {{ var a = take({literal}); return a; }}"
        );
        let hir = analyze_code_uninlined(&source);
        let arg = sole_call_argument(&hir);
        assert_eq!(
            arg.ty,
            HirType::Array {
                elem: Box::new(ty.clone()),
                size: ArraySize::Dynamic,
            },
            "a literal reaching a `{name}[]` parameter takes that parameter's shape"
        );
    }
}

/// A fixed `T[N]` parameter asks for the inline array, at the same width.
#[test]
fn test_a_fixed_size_parameter_keeps_the_inline_array() {
    let hir = analyze_code(
        "fn take(v : u64[3]) : i32 { return 0; }\n\
         fn main() : i32 { var a = take([1, 2, 3]); return a; }",
    )
    .expect("fixture must analyse");
    let arg = sole_call_argument(&hir);
    assert_eq!(
        arg.ty,
        HirType::Array {
            elem: Box::new(HirType::U64),
            size: ArraySize::Static(3),
        }
    );
    assert!(matches!(arg.kind, HirExprKind::ArrayInit(_)));
}

/// The parameter types a lambda argument rides on are the same ones an
/// array literal reads, so threading one must not cost the other.
#[test]
fn test_a_lambda_argument_still_infers_its_parameter_types() {
    let hir = analyze_code(
        "fn apply(f : (i64) => i64, x : i64) : i64 { return f(x); }\n\
         fn main() : i32 { return apply((v) => v + 1, 41) as i32; }",
    )
    .expect("an untyped lambda parameter must still infer from the slot");
    let lambda = hir
        .functions
        .iter()
        .find(|f| f.name.contains("lambda"))
        .expect("the lambda is hoisted to a function");
    assert_eq!(lambda.params[0].ty, HirType::I64);
}

/// A `T[N](v)` repeat reaching a `T[]` parameter is the same question: the
/// fill takes the element type and the buffer takes the slot's headered
/// shape, so the parameter's `.length` and bounds check have a header to
/// read.
#[test]
fn test_an_array_repeat_argument_is_built_against_the_parameter() {
    let hir = analyze_code_uninlined(
        "fn take(v : u64[]) : i32 { return 0; }
         fn main() : i32 { var a = take(u64[4](7)); return a; }",
    );
    assert_eq!(
        sole_call_argument(&hir).ty,
        HirType::Array {
            elem: Box::new(HirType::U64),
            size: ArraySize::Dynamic,
        }
    );
}

/// The one argument of the one call `main` makes, which every fixture here
/// writes as `let a = take(<literal>);`.
fn sole_call_argument(hir: &HirProgram) -> HirExpr {
    let main = hir
        .functions
        .iter()
        .find(|f| f.name == "main")
        .expect("the fixture declares a main");
    for s in &main.body.stmts {
        let HirStmtKind::VariableDecl(d) = &s.kind else {
            continue;
        };
        let Some(HirExprKind::Call(call)) = d.init.as_ref().map(|v| &v.kind) else {
            continue;
        };
        return call.args[0].clone();
    }
    panic!("the fixture binds one call with one argument")
}
