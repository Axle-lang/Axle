//! Sema dispatch for SIMD vector method calls + literal-list
//! constructor. Covers the happy paths for the surface forms
//! introduced in Commit 1 (Splat / Fma / Sum / LiteralConstruct)
//! and the five new error codes (E0714 … E0718).
//!
//! Float lane tests use `f64x4` because Axle today rejects implicit
//! `f64 → f32` narrowing (`let x : f32 = 0.0` fails with E0001),
//! and the language has no `0.0f32` literal yet. `f32x8` paths
//! exercise the same dispatch — only the lane scalar differs.

use super::super::analyze_code;

// ============ Happy paths ============

#[test]
fn simd_splat_f64x4_typechecks() {
    let src = "fn main() : void { \
                   let v : f64x4 = f64x4.splat(0.0); \
               }";
    assert!(
        analyze_code(src).is_ok(),
        "f64x4.splat(0.0) should typecheck"
    );
}

#[test]
fn simd_fma_f64x4_typechecks() {
    let src = "fn main() : void { \
                   let a : f64x4 = f64x4.splat(1.0); \
                   let b : f64x4 = f64x4.splat(2.0); \
                   let c : f64x4 = f64x4.splat(3.0); \
                   let r : f64x4 = f64x4.fma(a, b, c); \
               }";
    assert!(
        analyze_code(src).is_ok(),
        "f64x4.fma(a, b, c) should typecheck"
    );
}

#[test]
fn simd_sum_f64x4_returns_scalar_f64() {
    let src = "fn main() : void { \
                   let v : f64x4 = f64x4.splat(1.5); \
                   let s : f64 = f64x4.sum(v); \
               }";
    assert!(
        analyze_code(src).is_ok(),
        "f64x4.sum(v) should reduce to f64"
    );
}

#[test]
fn simd_literal_construct_f64x4() {
    let src = "fn main() : void { \
                   let v : f64x4 = f64x4(1.0, 2.0, 3.0, 4.0); \
               }";
    assert!(
        analyze_code(src).is_ok(),
        "f64x4(1.0, …, 4.0) literal-list constructor"
    );
}

#[test]
fn simd_splat_i32x4_integer_lane() {
    let src = "fn main() : void { \
                   let v : i32x4 = i32x4.splat(7); \
               }";
    assert!(analyze_code(src).is_ok(), "i32x4.splat(7) should typecheck");
}

// ============ Error paths ============

#[test]
fn simd_unknown_method_is_e0714() {
    let src = "fn main() : void { \
                   let v : f64x4 = f64x4.frobnicate(0.0); \
               }";
    assert!(
        analyze_code(src).is_err(),
        "f64x4.frobnicate() must be rejected"
    );
}

#[test]
fn simd_fma_arity_is_e0715() {
    let src = "fn main() : void { \
                   let a : f64x4 = f64x4.splat(1.0); \
                   let b : f64x4 = f64x4.splat(2.0); \
                   let r : f64x4 = f64x4.fma(a, b); \
               }";
    assert!(
        analyze_code(src).is_err(),
        "f64x4.fma with 2 args must be rejected (E0715)"
    );
}

#[test]
fn simd_literal_lane_mismatch_is_e0717() {
    let src = "fn main() : void { \
                   let v : f64x4 = f64x4(1.0, 2.0); \
               }";
    assert!(
        analyze_code(src).is_err(),
        "f64x4(1.0, 2.0) must be rejected (E0717: 2 args, expected 4)"
    );
}

#[test]
fn simd_fma_on_integer_vector_is_e0718() {
    let src = "fn main() : void { \
                   let a : i32x4 = i32x4.splat(1); \
                   let b : i32x4 = i32x4.splat(2); \
                   let c : i32x4 = i32x4.splat(3); \
                   let r : i32x4 = i32x4.fma(a, b, c); \
               }";
    assert!(
        analyze_code(src).is_err(),
        "i32x4.fma must be rejected (E0718: FMA requires float)"
    );
}

#[test]
fn simd_splat_wrong_scalar_type_is_e0716() {
    let src = "fn main() : void { \
                   let v : f64x4 = f64x4.splat(\"oops\"); \
               }";
    assert!(
        analyze_code(src).is_err(),
        "f64x4.splat(string) must be rejected (E0716)"
    );
}

// ============ Commit 2: Load / Store / Max / Min ============

#[test]
fn simd_load_typechecks() {
    let src = "fn main() : void { \
                   let xs : f64[4] = [1.0, 2.0, 3.0, 4.0]; \
                   let v : f64x4 = f64x4.load(xs, 0); \
               }";
    assert!(
        analyze_code(src).is_ok(),
        "f64x4.load(xs, 0) should typecheck"
    );
}

#[test]
fn simd_store_typechecks() {
    let src = "fn main() : void { \
                   let xs : f64[4] = [1.0, 2.0, 3.0, 4.0]; \
                   let v : f64x4 = f64x4.splat(7.5); \
                   f64x4.store(xs, 0, v); \
               }";
    assert!(
        analyze_code(src).is_ok(),
        "f64x4.store(xs, 0, v) should typecheck"
    );
}

#[test]
fn simd_vec_arith_typechecks() {
    let src = "fn main() : void { \
                   let a : f64x4 = f64x4.splat(1.0); \
                   let b : f64x4 = f64x4.splat(2.0); \
                   let sum : f64x4 = a + b; \
                   let prod : f64x4 = a * b; \
               }";
    assert!(
        analyze_code(src).is_ok(),
        "f64x4 + f64x4 / * f64x4 should typecheck"
    );
}

#[test]
fn simd_vec_arith_mismatched_lanes_rejected() {
    let src = "fn main() : void { \
                   let a : f64x4 = f64x4.splat(1.0); \
                   let b : f64x2 = f64x2.splat(2.0); \
                   let sum : f64x4 = a + b; \
               }";
    assert!(
        analyze_code(src).is_err(),
        "f64x4 + f64x2 must be rejected (mismatched lane count)"
    );
}

#[test]
fn simd_max_min_typecheck() {
    let src = "fn main() : void { \
                   let v : f64x4 = f64x4.splat(2.0); \
                   let hi : f64 = f64x4.max(v); \
                   let lo : f64 = f64x4.min(v); \
               }";
    assert!(
        analyze_code(src).is_ok(),
        "f64x4.max / .min should typecheck"
    );
}

// ============ HirProgram::uses_simd flag ============

#[test]
fn uses_simd_flag_set_when_program_calls_vector_builtins() {
    let src = "fn main() : void { \
                   let v : f64x4 = f64x4.splat(1.0); \
               }";
    let program = analyze_code(src).expect("should typecheck");
    assert!(
        program.uses_simd,
        "any VectorBuiltin call should flip HirProgram::uses_simd"
    );
}

// ============ Commit-2 ops: error-path coverage ============

#[test]
fn simd_load_wrong_arity_rejected() {
    let src = "fn main() : void { \
                   let xs : f64[4] = [1.0, 2.0, 3.0, 4.0]; \
                   let v : f64x4 = f64x4.load(xs); \
               }";
    assert!(
        analyze_code(src).is_err(),
        "f64x4.load with 1 arg must be rejected (E0715)"
    );
}

#[test]
fn simd_load_non_array_buf_rejected() {
    let src = "fn main() : void { \
                   let x : i32 = 5; \
                   let v : f64x4 = f64x4.load(x, 0); \
               }";
    assert!(
        analyze_code(src).is_err(),
        "f64x4.load on non-array `buf` must be rejected (E0716)"
    );
}

#[test]
fn simd_store_wrong_value_type_rejected() {
    let src = "fn main() : void { \
                   let xs : f64[4] = [1.0, 2.0, 3.0, 4.0]; \
                   let v : f64x2 = f64x2.splat(7.0); \
                   f64x4.store(xs, 0, v); \
               }";
    assert!(
        analyze_code(src).is_err(),
        "f64x4.store with f64x2 value must be rejected (E0716)"
    );
}

#[test]
fn simd_max_wrong_shape_rejected() {
    let src = "fn main() : void { \
                   let v : f64x2 = f64x2.splat(1.0); \
                   let hi : f64 = f64x4.max(v); \
               }";
    assert!(
        analyze_code(src).is_err(),
        "f64x4.max(f64x2) must be rejected (E0716)"
    );
}

#[test]
fn simd_select_wrong_mask_type_rejected() {
    let src = "fn main() : void { \
                   let mask : f64x4 = f64x4.splat(1.0); \
                   let a : f64x4 = f64x4.splat(2.0); \
                   let b : f64x4 = f64x4.splat(3.0); \
                   let r : f64x4 = f64x4.select(mask, a, b); \
               }";
    assert!(
        analyze_code(src).is_err(),
        "f64x4.select with float mask must be rejected (expected i64x4)"
    );
}

#[test]
fn simd_shuffle_wrong_indices_type_rejected() {
    let src = "fn main() : void { \
                   let v : f64x4 = f64x4.splat(1.0); \
                   let r : f64x4 = f64x4.shuffle(v, v); \
               }";
    assert!(
        analyze_code(src).is_err(),
        "f64x4.shuffle with non-i32-array indices must be rejected (E0716)"
    );
}

#[test]
fn uses_simd_flag_unset_for_non_simd_program() {
    let src = "fn main() : void { \
                   let x : i32 = 42; \
               }";
    let program = analyze_code(src).expect("should typecheck");
    assert!(
        !program.uses_simd,
        "non-SIMD program must leave HirProgram::uses_simd false"
    );
}
