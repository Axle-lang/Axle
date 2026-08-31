//! Regression: a generic class that compares its type parameter with
//! `==` / `!=` must lower to bitcode when instantiated at `f64`.
//!
//! `instantiate::body_subst::BodySubstituter` rewrites `expr.ty` on a
//! cloned generic body but must ALSO rewrite the embedded
//! `CmpBinary.unified_ty` — the type codegen reads (`ops/cmp.rs`) to
//! pick the integer-vs-float compare path. If it stays `TypeParam(0)`
//! after substitution, codegen takes the integer branch and calls
//! `into_int_value()` on a float value, panicking. The integer dims
//! (`i32`/`i64`) hide the bug — they fall through the int branch
//! harmlessly — so only an `f64` instantiation exercises it. This is
//! the same path the pure-Axle `ArrayList<f64>.contains` relies on.

use axle_codegen::Compiler;
use axle_sema::{analyze_with_opts, AnalyzeOptions};

/// Lower `src` through sema + codegen, returning whether bitcode
/// emission succeeded. Panics on lex/parse/sema failure — the inputs
/// here are expected to be well-formed; only the codegen step is
/// under test.
fn compiles_to_bitcode(src: &str) -> bool {
    let tokens = axle_lexer::tokenize(src).expect("lex must succeed");
    let program = axle_parser::parse(tokens).expect("parse must succeed");
    let hir = analyze_with_opts(&program, AnalyzeOptions::for_user()).expect("sema must succeed");
    Compiler::new("generic_float_cmp_test")
        .compile_hir_to_bitcode(&hir)
        .is_ok()
}

#[test]
fn test_generic_eq_f64_instantiation_lowers_to_bitcode() {
    // `matches` compares `T == T`; instantiated at f64 it must emit an
    // `fcmp`, not an `icmp` on a float (which used to panic).
    let src = r#"
        class Box<T> {
            pub(file) value : T,
            constructor(v : T) { self.value = v; }
            pub fn matches(self, other : T) : bool { return self.value == other; }
            pub fn differs(self, other : T) : bool { return self.value != other; }
        }
        fn main() : i32 {
            let b : Box<f64> = new Box<f64>(1.5);
            if (b.matches(1.5) && !b.differs(1.5)) { return 0; }
            return 1;
        }
    "#;
    assert!(
        compiles_to_bitcode(src),
        "Box<f64> with a generic `==`/`!=` must lower to bitcode"
    );
}

#[test]
fn test_generic_eq_i64_instantiation_still_lowers() {
    // The integer counterpart — must keep working (icmp path).
    let src = r#"
        class Box<T> {
            pub(file) value : T,
            constructor(v : T) { self.value = v; }
            pub fn matches(self, other : T) : bool { return self.value == other; }
        }
        fn main() : i32 {
            let b : Box<i64> = new Box<i64>(7);
            if (b.matches(7)) { return 0; }
            return 1;
        }
    "#;
    assert!(
        compiles_to_bitcode(src),
        "Box<i64> with a generic `==` must lower to bitcode"
    );
}
