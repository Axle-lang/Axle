//! The partial move of a `match` scrutinee when a payload binder is handed on.
//!
//! A binder projects a slot of the scrutinee's inline union, and the enum's
//! tag-keyed `DropEnumPayload` releases that slot at scope exit. Handing the
//! binder to a new owner is therefore a **move out of the scrutinee**, and the
//! two halves are both emission facts:
//!
//! * the union slot is cleared to null when the arm body starts — not when the
//!   pattern matches, since a guard may still reject the arm;
//! * the teardown reads the pointer before releasing, because the tag still
//!   names the variant whose payload has already left.
//!
//! A binder that leaves its arm on one path only (`return g` in a branch) still
//! owns it on the other, so the arm's own end carries its release — anchored to
//! `match.arm0` rather than counted module-wide, since the same release appears
//! in unrelated teardowns.

use axle_codegen::OptLevel;

use super::support::{block_named, emit_ir_raw, function_body, workspace_root};

/// A class payload moved into an `own` parameter: the caller's arm releases
/// nothing, the callee owns the payload.
const OWNED: &str = "tests/samples/compile_pass/memory/match_payload_binder_handed_to_own.axle";
/// A string payload returned on one path and released by the arm on the other.
const RETURNED: &str =
    "tests/samples/compile_pass/memory/match_payload_binder_returned_or_released.axle";
/// The same class payload read through a borrowed parameter: no move.
const BORROWED: &str =
    "tests/samples/compile_pass/memory/match_payload_binder_read_by_a_borrowed_callee.axle";

/// The first arm's body block, where every move of this arm is committed.
const ARM: &str = "match.arm0";
/// The store that makes the move partial.
const CANCELLED_SLOT: &str = "store ptr null";
/// The null test guarding a payload field's teardown.
const NULL_TEST: &str = "drop_enum.is_null";
/// The block holding the release behind that test.
const NULL_TEST_WORK: &str = "drop_enum.nonnull";
/// The runtime release of a `string` payload.
const STRING_FREE: &str = "axle_string_free";

fn raw(sample: &str) -> String {
    emit_ir_raw(&workspace_root().join(sample), OptLevel::O0)
        .unwrap_or_else(|error| panic!("{sample} must compile: {error:?}"))
}

/// The binder owns the payload, so the scrutinee's union slot is cleared on the
/// matched path and its teardown leaves the null alone.
#[test]
fn test_owned_payload_binder_clears_the_scrutinee_slot() {
    let ir = raw(OWNED);
    let main = function_body(&ir, "main");
    let arm = block_named(main, ARM);

    assert!(
        arm.contains(CANCELLED_SLOT),
        "the arm must clear the union slot the binder took, or the enum frees \
         the payload the callee owns:\n{arm}"
    );
    assert!(
        main.contains(NULL_TEST),
        "the enum's teardown must test the slot's pointer, not only its tag:\n{main}"
    );
    assert!(
        main.contains(NULL_TEST_WORK),
        "the guarded release block must be emitted alongside its null test:\n{main}"
    );
}

/// A binder returned on one path and alive on the other is released at the
/// arm's end — the union slot it came from will not do it.
///
/// The release lands in the block control rejoins at after the arm's
/// conditional `return`, not in `match.arm0` itself; it is told apart from the
/// enum's teardown by not sitting in a `drop_enum.*` case block.
#[test]
fn test_returned_payload_binder_releases_at_the_arm() {
    let ir = raw(RETURNED);
    let pick = function_body(&ir, "pick");
    let arm = block_named(pick, ARM);

    assert!(
        arm.contains(CANCELLED_SLOT),
        "the arm must clear the union slot the binder took:\n{arm}"
    );
    let arm_release = pick
        .split("\n\n")
        .filter(|block| block.contains(STRING_FREE))
        .any(|block| !block.contains("drop_enum."));
    assert!(
        arm_release,
        "the path that stays in the arm must release the binder there, not \
         leave it to the enum:\n{pick}"
    );
}

/// The twin: a borrowed callee reads the payload, nothing moves, and the
/// scrutinee keeps the one release. Clearing the slot here would lose the
/// payload.
#[test]
fn test_borrowed_payload_binder_leaves_the_scrutinee_slot_alone() {
    let ir = raw(BORROWED);
    let main = function_body(&ir, "main");
    let arm = block_named(main, ARM);

    assert!(
        !arm.contains(CANCELLED_SLOT),
        "a read is not a move: the scrutinee still owns the payload:\n{arm}"
    );
}
