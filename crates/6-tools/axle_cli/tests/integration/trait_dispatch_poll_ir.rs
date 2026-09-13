//! IR-text guard: a virtual call whose implementors cannot throw emits no
//! `axle_has_exception` poll.
//!
//! A trait call dispatches to a **closed** set of bodies. Codegen emits a
//! `switch` over exactly the `trait_dispatch_rows` rows, keyed on the receiver's
//! `__type_id`, and its default arm calls `axle_panic_msg` and aborts — a
//! receiver outside the set runs no body at all. The join of `may_throw` over
//! the rows is therefore an upper bound on what the dispatch can raise, and
//! if that set were wrong the `switch` would already be wrong.
//!
//! Both halves of the fix show here. Sema's `may_throw` takes those rows as
//! precise call edges instead of tainting every dispatching function
//! `unresolvable`, which is what keeps the *callers* poll-free; codegen then
//! gates the merge-block poll on the same set.
//!
//! Read on the **raw** module. The `-O1` pipeline's `always-inline` folds a
//! statically-typed receiver's dispatch away entirely, so the optimised dump
//! shows no `switch` to have elided a poll after — the guard would pass over
//! any emission at all.

use axle_codegen::OptLevel;

use super::support::{emit_ir_raw, workspace_root};

const CLEAN: &str = "tests/samples/compile_pass/oop/trait_dispatch_no_throw_skips_poll.axle";
const THROWING: &str =
    "tests/samples/compile_pass/oop/trait_dispatch_throwing_impl_keeps_poll.axle";

/// `(dispatch sites, unwind polls)` in the raw module.
fn dispatch_and_polls(sample: &str) -> (usize, usize) {
    let ir = emit_ir_raw(&workspace_root().join(sample), OptLevel::O1)
        .unwrap_or_else(|e| panic!("raw emit {sample}: {e}"));
    (
        ir.matches("trait.merge").count(),
        ir.matches("call i1 @axle_has_exception").count(),
    )
}

#[test]
fn trait_dispatch_over_non_throwing_implementors_emits_no_poll() {
    let (dispatches, polls) = dispatch_and_polls(CLEAN);
    assert!(
        dispatches > 0,
        "the sample must actually dispatch through a trait, or the guard \
         proves only that a program with no dispatch has no poll"
    );
    assert_eq!(
        polls, 0,
        "no body reachable from the switch can throw, so the merged path has \
         nothing to poll for — and no caller is tainted into polling either"
    );
}

/// The control. One implementor of the same trait throws; the poll must come
/// back — including for the receiver that never throws at runtime, because
/// the reachable *set* decides, not the path taken.
#[test]
fn trait_dispatch_over_a_throwing_implementor_keeps_its_poll() {
    let (dispatches, polls) = dispatch_and_polls(THROWING);
    assert!(
        dispatches > 0,
        "the control must dispatch through a trait too"
    );
    assert!(
        polls > 0,
        "an implementor that can throw must keep the unwind poll — without \
         this half, a guard asserting 0 polls in the clean sample would also \
         pass on a compiler that never emits one"
    );
}
