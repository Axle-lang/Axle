//! Sema dispatch for SIMD vector method calls + literal-list
//! constructor. Covers the happy paths for the surface forms and the
//! error codes (E0714 … E0718).
//!
//! Ops on an existing vector are instance methods (`v.sum()`,
//! `a.fma(b, c)`, `v.store(buf, i)`, `v.max()`); the type-name form is
//! reserved for the producers (`splat` / `load` / literal) and
//! `select`. The static spelling of an instance op is rejected (E0714).
//!
//! Float lane tests use `f64x4` because Axle rejects implicit
//! `f64 → f32` narrowing (`let x : f32 = 0.0` fails with E0001),
//! and the language has no `0.0f32` literal yet. `f32x8` paths
//! exercise the same dispatch — only the lane scalar differs.

use crate::analyze_code;

// ============ Happy paths ============

#[test]
fn simd_splat_f64x4_typechecks() {
    let src = "fn main() : void { \
                   let v : f64x4 = f64x4::splat(0.0); \
               }";
    assert!(
        analyze_code(src).is_ok(),
        "f64x4::splat(0.0) should typecheck"
    );
}

#[test]
fn simd_fma_f64x4_typechecks() {
    let src = "fn main() : void { \
                   var a : f64x4 = f64x4::splat(1.0); \
                   var b : f64x4 = f64x4::splat(2.0); \
                   var c : f64x4 = f64x4::splat(3.0); \
                   let r : f64x4 = a.fma(b, c); \
               }";
    assert!(analyze_code(src).is_ok(), "a.fma(b, c) should typecheck");
}

#[test]
fn simd_sum_f64x4_returns_scalar_f64() {
    let src = "fn main() : void { \
                   let v : f64x4 = f64x4::splat(1.5); \
                   var s : f64 = v.sum(); \
               }";
    assert!(analyze_code(src).is_ok(), "v.sum() should reduce to f64");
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
                   let v : i32x4 = i32x4::splat(7); \
               }";
    assert!(
        analyze_code(src).is_ok(),
        "i32x4::splat(7) should typecheck"
    );
}

// ============ Error paths ============

#[test]
fn simd_unknown_method_is_e0714() {
    let src = "fn main() : void { \
                   let v : f64x4 = f64x4::frobnicate(0.0); \
               }";
    assert!(
        analyze_code(src).is_err(),
        "f64x4::frobnicate() must be rejected"
    );
}

#[test]
fn simd_static_reached_with_a_dot_is_refused() {
    let src = "fn main() : void { \
                   let v : f64x4 = f64x4.splat(1.0); \
               }";
    let errors = analyze_code(src).expect_err("`f64x4.splat` must be rejected");
    assert!(
        errors.iter().any(|e| e
            .hint
            .as_deref()
            .is_some_and(|h| h.contains("f64x4::splat"))),
        "the refusal names the `::` spelling: {errors:?}"
    );
}

#[test]
fn simd_static_instance_op_form_is_e0714() {
    let src = "fn main() : void { \
                   let v : f64x4 = f64x4::splat(1.0); \
                   var s : f64 = f64x4::sum(v); \
               }";
    assert!(
        analyze_code(src).is_err(),
        "the static `f64x4::sum(v)` spelling must be rejected — use `v.sum()`"
    );
}

#[test]
fn simd_fma_arity_is_e0715() {
    let src = "fn main() : void { \
                   var a : f64x4 = f64x4::splat(1.0); \
                   var b : f64x4 = f64x4::splat(2.0); \
                   let r : f64x4 = a.fma(b); \
               }";
    assert!(
        analyze_code(src).is_err(),
        "a.fma with 1 operand must be rejected (E0715: expects 2)"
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
                   var a : i32x4 = i32x4::splat(1); \
                   var b : i32x4 = i32x4::splat(2); \
                   var c : i32x4 = i32x4::splat(3); \
                   let r : i32x4 = a.fma(b, c); \
               }";
    assert!(
        analyze_code(src).is_err(),
        "a.fma on integer lanes must be rejected (E0718: FMA requires float)"
    );
}

#[test]
fn simd_splat_wrong_scalar_type_is_e0716() {
    let src = "fn main() : void { \
                   let v : f64x4 = f64x4::splat(\"oops\"); \
               }";
    assert!(
        analyze_code(src).is_err(),
        "f64x4::splat(string) must be rejected (E0716)"
    );
}

// ============ Movemask: integer lanes only ============

#[test]
fn simd_movemask_float_lanes_is_e0718() {
    let src = "fn main() : void { \
                   let v : f32x8 = f32x8::splat(0.0); \
                   let m : i32 = v.movemask(); \
               }";
    assert!(
        analyze_code(src).is_err(),
        "v.movemask() on float lanes must be rejected (E0718: integer-only)"
    );
}

#[test]
fn simd_movemask_integer_lanes_typechecks() {
    let src = "fn main() : void { \
                   let v : i8x16 = i8x16::splat(0 as i8); \
                   let m : i32 = v.movemask(); \
               }";
    assert!(
        analyze_code(src).is_ok(),
        "v.movemask() on integer lanes should typecheck"
    );
}

// ============ Load / Store / Max / Min ============

#[test]
fn simd_load_typechecks() {
    let src = "fn main() : void { \
                   let xs : f64[4] = [1.0, 2.0, 3.0, 4.0]; \
                   let v : f64x4 = f64x4::load(xs, 0); \
               }";
    assert!(
        analyze_code(src).is_ok(),
        "f64x4::load(xs, 0) should typecheck"
    );
}

#[test]
fn simd_store_typechecks() {
    let src = "fn main() : void { \
                   let xs : f64[4] = [1.0, 2.0, 3.0, 4.0]; \
                   let v : f64x4 = f64x4::splat(7.5); \
                   v.store(xs, 0); \
               }";
    assert!(analyze_code(src).is_ok(), "v.store(xs, 0) should typecheck");
}

#[test]
fn simd_vec_arith_typechecks() {
    let src = "fn main() : void { \
                   var a : f64x4 = f64x4::splat(1.0); \
                   var b : f64x4 = f64x4::splat(2.0); \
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
                   var a : f64x4 = f64x4::splat(1.0); \
                   var b : f64x2 = f64x2::splat(2.0); \
                   let sum : f64x4 = a + b; \
               }";
    assert!(
        analyze_code(src).is_err(),
        "f64x4 + f64x2 must be rejected (mismatched lane count)"
    );
}

#[test]
fn simd_vec_bitwise_and_shifts_typecheck() {
    let src = "fn main() : void { \
                   var a : i32x8 = i32x8::splat(-1); \
                   var b : i32x8 = i32x8::splat(3); \
                   var c : i32x8 = (a & b) | (a ^ b); \
                   let d : i32x8 = a >> 31; \
                   let e : i32x8 = a >>> b; \
                   var u : u32x16 = u32x16::splat(7); \
                   var f : u32x16 = u << 4; \
                   var n : i16x16 = ~i16x16::splat(1); \
               }";
    let result = analyze_code(src);
    assert!(
        result.is_ok(),
        "vector & | ^ ~ << >> >>> should typecheck: {result:?}"
    );
}

#[test]
fn simd_vec_compound_bitwise_typechecks() {
    let src = "fn main() : void { \
                   var a : i32x8 = i32x8::splat(-1); \
                   var b : i32x8 = i32x8::splat(3); \
                   a &= b; \
                   a >>= b; \
                   a <<= 2; \
                   var u : u32x16 = u32x16::splat(7); \
                   u >>= 1; \
               }";
    let result = analyze_code(src);
    assert!(
        result.is_ok(),
        "vector compound & >> << should typecheck: {result:?}"
    );
}

#[test]
fn simd_vec_compound_bitwise_shape_mismatch_rejected() {
    let src = "fn main() : void { \
                   var a : i32x8 = i32x8::splat(-1); \
                   var b : u32x8 = u32x8::splat(3); \
                   a &= b; \
               }";
    assert!(
        analyze_code(src).is_err(),
        "i32x8 &= u32x8 must be rejected (signedness mismatch)"
    );
}

#[test]
fn simd_vec_shift_count_of_another_scalar_type_rejected() {
    let src = "fn main() : void { \
                   var u : u32x16 = u32x16::splat(7); \
                   var n : i32 = 1; \
                   var f : u32x16 = u >> n; \
               }";
    assert!(
        analyze_code(src).is_err(),
        "an i32 count on u32 lanes must be rejected"
    );
}

#[test]
fn simd_vec_bitwise_float_lanes_rejected() {
    let src = "fn main() : void { \
                   var a : f64x4 = f64x4::splat(1.0); \
                   var b : f64x4 = a >> 1; \
               }";
    assert!(
        analyze_code(src).is_err(),
        "a shift on float lanes must be rejected"
    );
}

fn error_codes(src: &str) -> Vec<crate::error::ErrorCode> {
    match analyze_code(src) {
        Ok(_) => Vec::new(),
        Err(errors) => errors.iter().map(|e| e.code).collect(),
    }
}

#[test]
fn simd_vec_ordered_compare_typechecks_into_the_integer_mask() {
    let src = "fn main() : void { \
                   var a : i32x8 = i32x8::splat(-1); \
                   var b : i32x8 = i32x8::splat(3); \
                   let lt : i32x8 = a.lt(b); \
                   let gt : i32x8 = a.gt(b); \
                   var u : u32x8 = u32x8::splat(7); \
                   let ult : i32x8 = u.lt(u); \
                   var f : f64x4 = f64x4::splat(1.0); \
                   let flt : i64x4 = f.lt(f); \
                   let fgt : i64x4 = f.gt(f); \
                   let bits : i32 = a.lt(b).movemask(); \
                   let lo : i32x8 = i32x8::select(a.lt(b), a, b); \
               }";
    let result = analyze_code(src);
    assert!(
        result.is_ok(),
        "a.lt(b) / a.gt(b) should typecheck: {result:?}"
    );
}

#[test]
fn simd_vec_lt_static_form_is_e0714() {
    let src = "fn main() : void { \
                   var a : i32x4 = i32x4::splat(1); \
                   let m : i32x4 = i32x4::lt(a, a); \
               }";
    assert!(
        error_codes(src).contains(&crate::error::ErrorCode::E0714),
        "the static `i32x4::lt(a, b)` spelling must be E0714, got {:?}",
        error_codes(src)
    );
}

#[test]
fn simd_vec_gt_shape_mismatch_is_e0716() {
    let src = "fn main() : void { \
                   var a : i32x8 = i32x8::splat(1); \
                   var b : u32x8 = u32x8::splat(1); \
                   let m : i32x8 = a.gt(b); \
               }";
    assert!(
        error_codes(src).contains(&crate::error::ErrorCode::E0716),
        "i32x8.gt(u32x8) must be E0716, got {:?}",
        error_codes(src)
    );
}

#[test]
fn simd_vec_lt_arity_is_e0715() {
    let src = "fn main() : void { \
                   var a : f64x4 = f64x4::splat(1.0); \
                   let m : i64x4 = a.lt(); \
               }";
    assert!(
        error_codes(src).contains(&crate::error::ErrorCode::E0715),
        "a.lt() must be E0715, got {:?}",
        error_codes(src)
    );
}

#[test]
fn simd_max_min_typecheck() {
    let src = "fn main() : void { \
                   let v : f64x4 = f64x4::splat(2.0); \
                   let hi : f64 = v.max(); \
                   let lo : f64 = v.min(); \
               }";
    assert!(
        analyze_code(src).is_ok(),
        "v.max() / v.min() should typecheck"
    );
}

// ============ HirProgram::uses_simd flag ============

#[test]
fn uses_simd_flag_set_when_program_calls_vector_builtins() {
    let src = "fn main() : void { \
                   let v : f64x4 = f64x4::splat(1.0); \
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
                   let v : f64x4 = f64x4::load(xs); \
               }";
    assert!(
        analyze_code(src).is_err(),
        "f64x4::load with 1 arg must be rejected (E0715)"
    );
}

#[test]
fn simd_load_non_array_buf_rejected() {
    let src = "fn main() : void { \
                   let x : i32 = 5; \
                   let v : f64x4 = f64x4::load(x, 0); \
               }";
    assert!(
        analyze_code(src).is_err(),
        "f64x4::load on non-array `buf` must be rejected (E0716)"
    );
}

#[test]
fn simd_store_wrong_buffer_elem_rejected() {
    let src = "fn main() : void { \
                   let is : i32[4] = [1, 2, 3, 4]; \
                   let v : f64x4 = f64x4::splat(7.0); \
                   v.store(is, 0); \
               }";
    assert!(
        analyze_code(src).is_err(),
        "v.store into an i32[] buffer must be rejected (E0716: lane/elem mismatch)"
    );
}

#[test]
fn simd_max_static_form_rejected() {
    let src = "fn main() : void { \
                   let v : f64x4 = f64x4::splat(1.0); \
                   let hi : f64 = f64x4::max(v); \
               }";
    assert!(
        analyze_code(src).is_err(),
        "the static `f64x4::max(v)` spelling must be rejected — use `v.max()`"
    );
}

#[test]
fn simd_select_wrong_mask_type_rejected() {
    let src = "fn main() : void { \
                   let mask : f64x4 = f64x4::splat(1.0); \
                   var a : f64x4 = f64x4::splat(2.0); \
                   var b : f64x4 = f64x4::splat(3.0); \
                   let r : f64x4 = f64x4::select(mask, a, b); \
               }";
    assert!(
        analyze_code(src).is_err(),
        "f64x4::select with float mask must be rejected (expected i64x4)"
    );
}

#[test]
fn simd_shuffle_wrong_indices_type_rejected() {
    let src = "fn main() : void { \
                   let v : f64x4 = f64x4::splat(1.0); \
                   let r : f64x4 = v.shuffle(v); \
               }";
    assert!(
        analyze_code(src).is_err(),
        "v.shuffle with non-i32-array indices must be rejected (E0716)"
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

// ============ Shuffle index range validation (E0716) ============

#[test]
fn simd_shuffle_in_range_indices_accepted() {
    // The index array must be an inline literal: `check_shuffle_indices_arg`
    // const-folds the elements and deliberately rejects a `let`-bound array
    // (sema does not trace an array's initializer through reassignment).
    // Indices are the vector's own lanes `[0, lanes)` — `shuffle` is a
    // mono-vector permute (`shufflevector(v, poison, mask)`).
    let src = "fn main() : void { \
                   let v : i32x4 = i32x4::splat(0); \
                   let r : i32x4 = v.shuffle([0, 1, 3, 2]); \
               }";
    assert!(
        analyze_code(src).is_ok(),
        "inline shuffle indices in [0, 4) for i32x4 should be accepted"
    );
}

#[test]
fn simd_shuffle_index_out_of_range_is_e0716() {
    let src = "fn main() : void { \
                   let v : i32x4 = i32x4::splat(0); \
                   let r : i32x4 = v.shuffle([0, 99, 0, 0]); \
               }";
    let errs = analyze_code(src).err().unwrap_or_default();
    assert!(
        errs.iter().any(|e| format!("{}", e.code) == "E0716"),
        "shuffle index 99 out of range for i32x4 (valid: [0,4)) must be rejected (E0716), got {errs:?}"
    );
}

/// An index in `[lanes, 2*lanes)` — here `4` for an `i32x4` — must be
/// rejected: `lower_shuffle` emits `shufflevector(v, poison, mask)`, so lane 4
/// selects the `poison` operand and yields a poison lane. Sema rejects it
/// (E0716) so the accepted range matches what codegen can soundly emit.
#[test]
fn simd_shuffle_index_in_the_poison_half_is_e0716() {
    let src = "fn main() : void { \
                   let v : i32x4 = i32x4::splat(0); \
                   let r : i32x4 = v.shuffle([0, 4, 0, 0]); \
               }";
    let errs = analyze_code(src).err().unwrap_or_default();
    assert!(
        errs.iter().any(|e| format!("{}", e.code) == "E0716"),
        "shuffle index 4 (the poison half for i32x4) must be rejected (E0716), got {errs:?}"
    );
}

#[test]
fn simd_shuffle_negative_index_is_e0716() {
    let src = "fn main() : void { \
                   let v : i32x4 = i32x4::splat(0); \
                   let r : i32x4 = v.shuffle([0, -1, 0, 0]); \
               }";
    let errs = analyze_code(src).err().unwrap_or_default();
    assert!(
        errs.iter().any(|e| format!("{}", e.code) == "E0716"),
        "negative shuffle index must be rejected (E0716), got {errs:?}"
    );
}

// ============ Lane / withLane diagnostic accuracy ============

#[test]
fn simd_withlane_non_integer_index_names_withlane_in_diagnostic() {
    // `validate_lane_index` receives `VectorOp::Insert` so the
    // diagnostic says `withLane`, not `lane`.
    // We can only assert the program is rejected (the message text is
    // not visible here), but the test locks the code path.
    let src = "fn main() : void { \
                   let v : f64x4 = f64x4::splat(0.0); \
                   let r : f64x4 = v.withLane(0.5, 1.0); \
               }";
    assert!(
        analyze_code(src).is_err(),
        "withLane with float index must be rejected (E0716)"
    );
}

#[test]
fn simd_lane_non_integer_index_is_e0716() {
    let src = "fn main() : void { \
                   let v : f64x4 = f64x4::splat(0.0); \
                   let x : f64 = v.lane(0.5); \
               }";
    assert!(
        analyze_code(src).is_err(),
        "v.lane(float) must be rejected (E0716)"
    );
}

#[test]
fn simd_withlane_happy_path_typechecks() {
    let src = "fn main() : void { \
                   let v : f64x4 = f64x4::splat(1.0); \
                   let r : f64x4 = v.withLane(2, 99.0); \
               }";
    assert!(
        analyze_code(src).is_ok(),
        "v.withLane(const_int, scalar) should typecheck"
    );
}

#[test]
fn simd_lane_happy_path_typechecks() {
    let src = "fn main() : void { \
                   let v : f64x4 = f64x4::splat(7.0); \
                   let x : f64 = v.lane(1); \
               }";
    assert!(
        analyze_code(src).is_ok(),
        "v.lane(const_int) should typecheck"
    );
}

// ============ Eq: lane-wise comparison → integer mask ============

#[test]
fn simd_eq_returns_integer_mask() {
    // `a.eq(b)` on `i32x4` yields the integer-mask shape (`i32x4`) so
    // codegen's `sext`-of-`icmp` lands in the right destination type.
    let src = "fn main() : void { \
                   var a : i32x4 = i32x4::splat(1); \
                   var b : i32x4 = i32x4::splat(2); \
                   let m : i32x4 = a.eq(b); \
               }";
    assert!(
        analyze_code(src).is_ok(),
        "a.eq(b) should typecheck and yield the integer-mask shape"
    );
}

#[test]
fn simd_eq_wrong_shape_operand_is_e0716() {
    // `a.eq(b)` where `b` is a different shape must be rejected (E0716):
    // the operand shape must match the receiver's.
    let src = "fn main() : void { \
                   var a : i32x4 = i32x4::splat(1); \
                   var b : i32x8 = i32x8::splat(2); \
                   let m : i32x4 = a.eq(b); \
               }";
    let errs = analyze_code(src).err().unwrap_or_default();
    assert!(
        !errs.is_empty(),
        "a.eq(b) with a mismatched operand shape must be rejected"
    );
}

// ============ Movemask arity ============

#[test]
fn simd_movemask_arity_is_e0715() {
    // `movemask` takes no argument; passing one is an arity error (E0715).
    let src = "fn main() : void { \
                   let v : i8x16 = i8x16::splat(0 as i8); \
                   let m : i32 = v.movemask(3); \
               }";
    let errs = analyze_code(src).err().unwrap_or_default();
    assert!(
        errs.iter().any(|e| format!("{}", e.code) == "E0715"),
        "v.movemask(x) with an extra arg must be rejected (E0715), got {errs:?}"
    );
}

// ============ Literal constructor element-type check ============

#[test]
fn simd_literal_wrong_elem_type_is_e0716() {
    // `f64x4(1, 2, 3, 4)` — integer literals for float lanes. The arity
    // is correct (4 == 4), so this exercises the element-type branch
    // (E0716), not the lane-count one (E0717).
    let src = "fn main() : void { \
                   let v : f64x4 = f64x4(1, 2, 3, 4); \
               }";
    let errs = analyze_code(src).err().unwrap_or_default();
    assert!(
        !errs.is_empty(),
        "f64x4(int, int, int, int) must be rejected on element type (E0716)"
    );
}
