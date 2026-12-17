//! IR-text guard for the name a horizontal min/max reduction gives its result.
//!
//! An `i32x4.max()` lowers to `llvm.vector.reduce.smax` (or `umax`), and a
//! `f64x4.max()` to `llvm.vector.reduce.fmax`. The label is cosmetic to the
//! linker and load-bearing to everyone else: it is what a reader of an
//! `--emit=llvm` dump navigates by, and what every IR-shape guard in this
//! directory anchors on. Naming an integer reduction `%vec.reduce.fmax` tells
//! both of them the lane is a float.
//!
//! A name is not something a run can check — a mislabelled reduction computes
//! the right answer — so the IR is the only place the question can be asked.
//!
//! Only the integer half is asked here. A float reduction is built as an
//! inline halving tree by `fold_lanes`, which names its steps `vec.reduce.*`
//! too; its shape is pinned by the IR-floor guards beside this one, and the
//! four-way label table is pinned beside the function that reads it, in
//! `vector_builtins::arithmetic::reduce`.

use axle_codegen::OptLevel;

use super::support::{emit_ir_raw, workspace_root};

/// `i32x4` / `u32x4` horizontal min and max: the integer half.
const INTEGER_LANES: &str = "tests/samples/compile_pass/simd/unsigned_lanes.axle";

fn labels(ir: &str) -> Vec<String> {
    let mut out: Vec<String> = ir
        .split(|c: char| !(c.is_alphanumeric() || c == '.' || c == '_'))
        .filter(|w| w.starts_with("vec.reduce."))
        .map(str::to_string)
        .collect();
    out.sort();
    out.dedup();
    out
}

#[test]
fn test_an_integer_horizontal_reduction_is_not_named_for_a_float_lane() {
    let ir = emit_ir_raw(&workspace_root().join(INTEGER_LANES), OptLevel::O0)
        .expect("the integer-lane sample must compile");
    let seen = labels(&ir);
    assert!(
        seen.iter().any(|l| l == "vec.reduce.imax"),
        "an integer horizontal max must be named for its lane — saw {seen:?}"
    );
    assert!(
        seen.iter().any(|l| l == "vec.reduce.imin"),
        "an integer horizontal min must be named for its lane — saw {seen:?}"
    );
    let float_named: Vec<&String> = seen
        .iter()
        .filter(|l| l.starts_with("vec.reduce.f"))
        .collect();
    assert!(
        float_named.is_empty(),
        "this program has no float lane, so a float-named reduction is the \
         label being keyed on the reduction's end rather than on the lane \
         type — saw {float_named:?}"
    );
    // The intrinsic the label describes: without it the assertions above would
    // hold over a program that emitted no reduction at all.
    assert!(
        ir.contains("llvm.vector.reduce.smax") || ir.contains("llvm.vector.reduce.umax"),
        "{INTEGER_LANES} must emit an integer horizontal reduction — IR:\n{ir}"
    );
}
