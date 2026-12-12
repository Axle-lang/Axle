//! IR-text guard for the read-modify-write fold
//! (`axle_sema_lowering::hir_builder::expr::assignment::rmw`).
//!
//! `count[seq[i]] = count[seq[i]] + 1` names the same indexed place twice.
//! Sema rebuilds it into the `Compound` node `count[seq[i]] += 1` produces, so
//! codegen resolves the place once: one evaluation of `seq[i]`, one bounds
//! guard, one address, then load / add / store through it. Without the fold
//! the place is lowered twice and the loop body carries two of each.
//!
//! Two assertions, both absolute — the count is the signal, not a ratio:
//!
//!   * exactly **one** `axle_panic_oob` call survives (two before the fold);
//!   * that one call is still there — the fold removes the duplicate guard,
//!     never the guard, so an out-of-range index still traps.
//!
//! Read at O1 so LLVM's own CSE cannot merge the duplicate guard behind the
//! pass's back and make an unfolded module look folded.

use axle_codegen::OptLevel;

use crate::support::{emit_ir, workspace_root};

const SAMPLE: &str = "tests/samples/compile_pass/optimize/rmw_index_single_guard.axle";

/// Count the emitted `axle_panic_oob` *calls* — one per surviving bounds
/// guard. The `declare` is excluded so the number is the guard count itself
/// rather than the guard count plus one.
fn oob_guards(ir: &str) -> usize {
    ir.matches("call void @axle_panic_oob").count()
}

#[test]
fn rmw_index_place_is_guarded_once() {
    let path = workspace_root().join(SAMPLE);
    let ir = emit_ir(&path, OptLevel::O1).expect("O1 emit of the RMW sample");
    let guards = oob_guards(&ir);

    // The sample holds exactly one indexed read-modify-write whose index
    // (`seq[i]`, a loaded value) is not statically in range for `count`.
    // Lowering the place once leaves one guard; lowering it twice leaves two. The
    // sample stores a local-dependent value into `seq` so the range analysis cannot
    // bound its cells and elide the guard: with none left the count would read 0
    // for a folded and an unfolded place alike.
    assert_eq!(
        guards, 1,
        "`count[seq[i]] = count[seq[i]] + 1` must lower its place once — \
         one bounds guard, not {guards}:\n{ir}"
    );
}
