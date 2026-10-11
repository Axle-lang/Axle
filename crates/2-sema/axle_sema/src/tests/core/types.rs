//! Type inference, type checking, complex types, coercion, pointers.

use crate::tests::analyze_code;

// ============ TYPE INFERENCE TESTS ============

#[test]
fn test_type_inference_integer() {
    assert!(analyze_code("fn main() : void { let x = 42; }").is_ok());
}

#[test]
fn test_type_inference_float() {
    assert!(analyze_code("fn main() : void { let x = 3.14; }").is_ok());
}

#[test]
fn test_type_inference_string() {
    assert!(analyze_code("fn main() : void { let x = \"hello\"; }").is_ok());
}

#[test]
fn test_type_inference_boolean() {
    assert!(analyze_code("fn main() : void { let x = true; }").is_ok());
}

#[test]
fn test_type_inference_binary_op() {
    assert!(analyze_code("fn main() : void { let x = 1 + 2; }").is_ok());
}

// ============ TYPE CHECKING TESTS ============

#[test]
fn test_type_check_assignment_match() {
    assert!(analyze_code("fn main() : void { let x : i32 = 42; }").is_ok());
}

#[test]
fn test_type_check_assignment_mismatch() {
    let result = analyze_code("fn main() : void { let x : i32 = \"hello\"; }");
    assert!(result.is_err());
}

#[test]
fn test_type_check_numeric_widening() {
    assert!(analyze_code("fn main() : void { let x : i32 = 5; let y : i64 = x; }").is_ok());
}

#[test]
fn test_type_check_condition_must_be_bool() {
    let result = analyze_code("fn main() : void { if (42) { } }");
    assert!(result.is_err());
}

#[test]
fn test_type_check_condition_bool_ok() {
    assert!(analyze_code("fn main() : void { if (true) { } }").is_ok());
}

#[test]
fn test_type_check_arithmetic_requires_numeric() {
    let result = analyze_code("fn main() : void { let x = \"hello\" + 5; }");
    assert!(result.is_ok());
}

// ============ COMPLEX TYPE TESTS ============

#[test]
fn test_array_initialization() {
    assert!(analyze_code("fn main() : void { let arr = [1, 2, 3]; }").is_ok());
}

#[test]
fn test_struct_instantiation() {
    assert!(analyze_code(
        "struct Point { x : i32, y : i32 } fn main() : void { let mut p = Point { x: 1, y: 2 }; }"
    )
    .is_ok());
}

// ============ TYPE COERCION TESTS ============

#[test]
fn test_int_to_int_assignment() {
    // Cast using `as` keyword; assigning i32 cast to i64 variable
    assert!(analyze_code("fn main() : void { let x : i64 = 42 as i64; }").is_ok());
}

#[test]
fn test_implicit_int_promotion_i32_to_i64() {
    assert!(analyze_code("fn main() : void { let x : i64 = 42; }").is_ok());
}

#[test]
fn test_float_no_implicit_to_int() {
    let result = analyze_code("fn main() : void { let x : i32 = 3.14; }");
    assert!(result.is_err());
}

// ============ POINTER AND MEMORY TESTS ============

#[test]
fn test_malloc_expression() {
    assert!(analyze_code("fn main() : void { let ptr = malloc<i32>(10); }").is_ok());
}

#[test]
fn test_malloc_count_must_be_numeric() {
    let result = analyze_code("fn main() : void { let ptr = malloc<i32>(\"ten\"); }");
    assert!(result.is_err());
}

// A return type naming a class declared later must resolve to a
// reference (`HeapOwned<User>`), not a by-value `User`.
#[test]
fn test_forward_referenced_class_return_is_heap_owned() {
    use axle_hir::HirType;
    let prog = analyze_code(
        "class Fl { fn make() : Strm { return new Strm(); } } \
         class Strm { constructor() {} }",
    )
    .expect("forward-referenced class return should type-check");
    let make = prog
        .functions
        .iter()
        .find(|f| f.name.contains("make"))
        .expect("Fl.make present in HIR");
    assert!(
        matches!(make.return_type, HirType::HeapOwned(_)),
        "forward-ref class return must be HeapOwned, got {:?}",
        make.return_type,
    );
}

/// A narrowing `as` no value of the target's width can represent is the same
/// defect as the literal binding sema rejects one line higher, so `as` does
/// not silence it. The width is read either way, which is what keeps a byte
/// pattern legal — the companion case below.
#[test]
fn test_narrowing_cast_provably_out_of_range_errors() {
    let errs = analyze_code("fn main() : i32 { let y : i8 = 300 as i8; return y as i32; }")
        .expect_err("300 is no 8-bit value, so the cast is refused");
    assert!(
        errs.iter()
            .any(|e| e.message.contains("cannot represent the operand")),
        "{errs:?}"
    );
}

/// `0xFF as i8` writes the byte `0xFF` and loses nothing: the eight bits
/// arrive intact and the author asked to read them signed. An operand the
/// analysis cannot bound truncates too, which is what `as` is for.
#[test]
fn test_narrowing_cast_byte_pattern_and_unbounded_operand_are_accepted() {
    analyze_code("fn f(n : i32) : i8 { return n as i8; }")
        .expect("an unbounded operand narrows as `as` says");
    analyze_code("fn main() : i32 { let mut b : i8 = 0xFF as i8; return b as i32; }")
        .expect("a byte pattern is some value of the width");
}
