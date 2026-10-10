//! An index access the relational engine cannot see keeps a check it has the
//! proof to discharge.
//!
//! Two shapes never reached the spine walk, and both failed the same quiet way:
//! the bound was proven, the store at the identical index was elided, and the
//! access beside it kept its compare, its branch and its panic block. Nothing was
//! wrong with the domain — the access was never recorded, so there was nothing to
//! elide.
//!
//! * A **reclaim's place**, grouped with the compiler-inserted statements
//!   declared transparent on a premise naming "no index access" — true of a
//!   `FreeArray`, false of this one.
//! * An index spelled as a **call argument**, which is evaluated in the node's
//!   in-state; only the callee's effects are a barrier. Unwalked, the elision
//!   depended on where the index was written rather than on what was proven.
//!
//! Read on the **raw** IR: the `-O1` pipeline runs `mem2reg` / `sroa` /
//! `simplifycfg`, which fold guards of their own, so a post-pass count cannot
//! tell a guard sema elided from one LLVM happened to prove.
use axle_codegen::OptLevel;

use super::support::{emit_ir_raw, workspace_root};

const RECLAIM: &str = "tests/samples/compile_pass/optimize/reclaim_slot_index_is_elided.axle";
const CALL_ARG: &str =
    "tests/samples/compile_pass/optimize/index_as_a_call_argument_is_elided.axle";

/// Raw `-O1` IR of `sample`.
fn raw(sample: &str) -> String {
    emit_ir_raw(&workspace_root().join(sample), OptLevel::O1).expect("raw emit")
}

/// Count `axle_panic_oob` calls inside the body of the function whose `define`
/// line contains `needle`. Scoped to one function on purpose: a whole-module
/// count is dominated by the sample's own string formatting, which would drown a
/// two-guard difference and make the assertion untestable.
fn oob_guards_in(ir: &str, needle: &str) -> usize {
    let mut inside = false;
    let mut n = 0;
    for line in ir.lines() {
        if line.starts_with("define") && line.contains(needle) {
            inside = true;
        } else if inside && line.starts_with('}') {
            break;
        } else if inside && line.contains("call void @axle_panic_oob") {
            n += 1;
        }
    }
    n
}

/// The reclaim half. `HashMap<string, i64>.put` carries two owned-element
/// stores, so two reclaims; both address a slot the container's own mask proof
/// already bounds.
#[test]
fn test_reclaim_place_is_elided_with_the_store_it_precedes() {
    let ir = raw(RECLAIM);
    assert!(
        ir.contains("define") && ir.contains("HashMap<string, i64>.put"),
        "the sample must instantiate a string-keyed map — an owned element is \
         what makes sema emit a reclaim at all:\n{ir}"
    );
    assert_eq!(
        oob_guards_in(&ir, "HashMap<string, i64>.put"),
        0,
        "a reclaim reads the slot the store beside it writes, so the proof that \
         elides the store elides it too — keeping a guard here means the access \
         was never recorded"
    );
}

/// The call-argument half, and its own control: the same reads through locals,
/// which the walk always handled. Both loops carry the same bound, so a
/// difference between them is a difference in spelling alone.
#[test]
fn test_index_as_a_call_argument_is_elided_like_one_through_a_local() {
    let ir = raw(CALL_ARG);
    let via_args = oob_guards_in(&ir, "Table.sweepViaArgs");
    let via_locals = oob_guards_in(&ir, "Table.sweepViaLocals");
    assert_eq!(
        via_locals, 0,
        "the control must be elided, or this test is measuring a lost proof \
         rather than an unwalked argument"
    );
    assert_eq!(
        via_args, via_locals,
        "`absorb(self.keys[r], self.vals[r])` and `let mut k = self.keys[r]; \
         absorb(k, …)` carry the same bound: {via_args} guards vs {via_locals}"
    );
}
