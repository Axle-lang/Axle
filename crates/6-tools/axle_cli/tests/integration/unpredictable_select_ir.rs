//! IR-text guard: a loop-resident `if` that chooses between two cheap values by
//! comparing two loaded values carries `!unpredictable` on its branch, and the
//! `if`s that are not that shape do not.
//!
//! The metadata is what lets LLVM keep the choice a conditional move: it folds
//! the diamond into a `select`, and the x86 backend then declines to rebuild the
//! branch it would otherwise prefer when the `select` sits on a loop-carried
//! chain. Without the stamp the claim is never made and the sift loop of a
//! binary heap keeps its data-dependent branch.
//!
//! The raw module is read for the placement claims — they are about what sema
//! handed codegen, before any LLVM pass could add or drop a node. The optimised
//! module is read once, for the one thing only the optimiser can show: that the
//! node reached the `select` it built.
//!
//! The control sample holds the shapes that must stay plain branches: a
//! condition fed by its own result, an arm that stores, a comparison of names,
//! and the same diamond outside any loop. A sema pass that stamped every `if`
//! would pass the first sample and fail this one.

use axle_codegen::OptLevel;

use super::support::{emit_ir, emit_ir_raw, function_body, workspace_root};

const SIFT: &str = "tests/samples/compile_pass/optimize/unpredictable_select_sift.axle";
const CONTROL: &str = "tests/samples/compile_pass/optimize/unpredictable_select_control.axle";

fn raw_ir(sample: &str) -> String {
    let path = workspace_root().join(sample);
    emit_ir_raw(&path, OptLevel::O1).unwrap_or_else(|e| panic!("emit {sample}: {e}"))
}

fn optimised_ir(sample: &str) -> String {
    let path = workspace_root().join(sample);
    emit_ir(&path, OptLevel::O3).unwrap_or_else(|e| panic!("emit {sample}: {e}"))
}

/// The conditional branches of `body` that carry the node.
fn unpredictable_branches(body: &str) -> Vec<&str> {
    body.lines()
        .map(str::trim)
        .filter(|line| line.starts_with("br i1 ") && line.contains("!unpredictable"))
        .collect()
}

/// The sift-down's smaller-child choice is the one stamped branch in the module,
/// and it sits in `heap_pop` — neither `heap_push`'s exit test nor `main`'s loops
/// are a choice between two values.
#[test]
fn test_sift_choice_branch_carries_unpredictable() {
    let ir = raw_ir(SIFT);
    let in_pop = unpredictable_branches(function_body(&ir, "heap_pop"));
    assert_eq!(
        in_pop.len(),
        1,
        "the smaller-child choice must carry `!unpredictable`:\n{ir}"
    );
    let elsewhere = unpredictable_branches(function_body(&ir, "heap_push")).len()
        + unpredictable_branches(function_body(&ir, "main")).len();
    assert_eq!(
        elsewhere, 0,
        "no other branch of the sample is a data-dependent choice:\n{ir}"
    );
}

/// The node has no operands: its presence is the claim.
#[test]
fn test_unpredictable_node_is_the_empty_node() {
    let ir = raw_ir(SIFT);
    let node = unpredictable_branches(function_body(&ir, "heap_pop"))
        .into_iter()
        .next()
        .and_then(|line| line.rsplit("!unpredictable ").next())
        .map(str::trim)
        .expect("the stamped branch names its node");
    assert!(
        ir.lines()
            .any(|line| line.trim() == format!("{node} = !{{}}")),
        "`{node}` must be the empty node:\n{ir}"
    );
}

/// None of the control's four `if`s is a data-dependent choice, so none of its
/// branches carries the node — which is also what makes the positive assertion
/// say something.
#[test]
fn test_control_shapes_carry_no_unpredictable_branch() {
    let ir = raw_ir(CONTROL);
    let stamped = unpredictable_branches(&ir);
    assert!(
        stamped.is_empty(),
        "a condition fed by its own result, a storing arm, a comparison of names \
         and a diamond outside a loop must stay plain branches: {stamped:?}\n{ir}"
    );
}

/// The optimiser folds the diamond into a `select` and carries the node onto it.
/// That is the instruction the x86 conditional-move converter reads, so a node
/// left on a branch that no longer exists would change nothing.
#[test]
fn test_optimised_sift_select_keeps_unpredictable() {
    let ir = optimised_ir(SIFT);
    let selects: Vec<&str> = ir
        .lines()
        .map(str::trim)
        .filter(|line| line.contains(" = select ") && line.contains("!unpredictable"))
        .collect();
    assert!(
        !selects.is_empty(),
        "the optimiser must carry `!unpredictable` onto the `select` it builds:\n{ir}"
    );
}
