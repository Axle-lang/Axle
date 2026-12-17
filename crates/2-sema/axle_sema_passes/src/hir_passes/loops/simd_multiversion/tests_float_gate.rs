//! The float gate of the gaining-loop probe, over bodies the front end lowers.
//!
//! A loop the vectoriser rewrites on float lanes need not compute on floats: it
//! may only copy elements or convert an integer. The gate must still hold such
//! a body, because a body it spares is a body whose float-lane loops never
//! reach the copy selection.

use super::tests::{analysed, function};

/// A loop whose only float is the element it stores, converted from an integer.
const CAST_ONLY: &str = "
fn widen(src : i32[], mut dst : f32[], n : i32) : void {
    for (i of 0..n) { dst[i] = src[i] as f32; }
}

fn main() : i32 {
    let src : i32[] = new i32[16];
    var dst : f32[] = new f32[16];
    widen(src, mut dst, 16);
    if (dst[0] == 0.0) { return 0; }
    return 1;
}
";

/// A loop that copies float elements and computes nothing on them.
const COPY_ONLY: &str = "
fn mirror(src : f32[], mut dst : f32[], n : i32) : void {
    for (i of 0..n) { dst[i] = src[i]; }
}

fn main() : i32 {
    let src : f32[] = new f32[16];
    var dst : f32[] = new f32[16];
    mirror(src, mut dst, 16);
    if (dst[0] == 0.0) { return 0; }
    return 1;
}
";

/// A loop over integers throughout.
const INTEGER_ONLY: &str = "
fn bump(src : i32[], mut dst : i32[], n : i32) : void {
    for (i of 0..n) { dst[i] = src[i] + 1; }
}

fn main() : i32 {
    let src : i32[] = new i32[16];
    var dst : i32[] = new i32[16];
    bump(src, mut dst, 16);
    return dst[0];
}
";

#[test]
fn test_float_gate_holds_a_loop_whose_only_float_is_a_converted_element() {
    let program = analysed(CAST_ONLY);
    let widen = function(&program, "widen").expect("widen is lowered");
    assert!(widen.body.holds_float_value());
}

#[test]
fn test_float_gate_holds_a_loop_that_only_copies_float_elements() {
    let program = analysed(COPY_ONLY);
    let mirror = function(&program, "mirror").expect("mirror is lowered");
    assert!(mirror.body.holds_float_value());
}

#[test]
fn test_float_gate_spares_a_loop_over_integers() {
    let program = analysed(INTEGER_ONLY);
    let bump = function(&program, "bump").expect("bump is lowered");
    assert!(!bump.body.holds_float_value());
}
