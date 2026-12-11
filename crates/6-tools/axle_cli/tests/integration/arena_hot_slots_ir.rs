//! IR-text guard: the arena fast path reads slots, not thread-locals.
//!
//! The inlined bump path needs three pieces of arena state — the cursor, the
//! active chunk's base pointer, its offset cap. All three live in thread-local
//! globals, and LLVM cannot hoist their loads out of an allocation loop at any
//! level: the globals' addresses are handed to `axle_arena_alloc_slow`, and the
//! loop stores through arena pointers, so alias analysis has to assume a store
//! may have written them. Codegen therefore keeps all three in entry-block
//! slots whose address never escapes, and `mem2reg` promotes them to φs.
//!
//! The count of chunk-global loads in the module is *not* the property: it is
//! two either way (an entry seed plus a cold refill, versus two per-iteration
//! loads). What changed is where they sit, so the assertions are about block
//! membership — the two hot blocks must be free of them.
//!
//! The sample's own exit code carries the other half. It allocates across
//! several chunk swaps and reads the previous node every iteration, so a base
//! or cap left stale across a swap is a wrong sum, not an unobserved pointer.
//!
//! What this fails against is the *whole* mechanism gone — the shape before the
//! slots existed, where the cap was loaded in the block computing `arena.fits`
//! and the base in `arena.fast`. Deleting only the fast-path read while leaving
//! the slots and their refill in place does **not** redden it, and that is not a
//! weakness: with the refill keeping slot and global in lock-step, `early-cse`
//! forwards the entry seed into the loop and reaches the same IR. The slots plus
//! their refill are the mechanism; the read site alone is a spelling.

use axle_codegen::OptLevel;

use axle_common::abi::symbol;

use axle_codegen_lowering::labels;

use super::support::{block_labelled, block_named, emit_ir, workspace_root};

const SAMPLE: &str = "tests/samples/compile_pass/memory/arena_loop_reads_no_thread_local.axle";

/// The two blocks `block` ends by branching to, `true` edge first.
fn branch_targets(block: &str) -> [&str; 2] {
    let branch = block
        .lines()
        .rev()
        .find(|line| line.trim_start().starts_with("br i1 "))
        .unwrap_or_else(|| {
            panic!(
                "the block ends in no conditional branch:
{block}"
            )
        });
    let mut labels = branch
        .split("label %")
        .skip(1)
        .map(|rest| rest.split([',', ' ']).next().unwrap_or(rest));
    match (labels.next(), labels.next()) {
        (Some(taken), Some(not_taken)) => [taken, not_taken],
        _ => panic!("a conditional branch names two blocks: {branch}"),
    }
}

#[test]
fn arena_fast_path_reads_the_chunk_slots_not_the_globals() {
    let ir = emit_ir(&workspace_root().join(SAMPLE), OptLevel::O1)
        .expect("O1 emit of the arena hot-slot sample");

    // The loop's own bump check, in the body block, is the one asserted: the
    // first allocation sits in the entry block beside the seed loads, so its
    // check reads the cap the seed just loaded, which is the slot's value.
    let fits_block = block_labelled(&ir, "while.body");
    assert!(
        fits_block.contains(labels::LL_ARENA_FITS),
        "the loop body must carry its bump check:
{fits_block}"
    );
    assert!(
        !fits_block.contains(&format!("@{}", symbol::ARENA_CHUNK_END)),
        "the bump check must read the cap from its slot, not the thread-local:
{fits_block}"
    );

    // The address materialisation lives in the fast block the check leads to.
    let [fast_label, slow_label] = branch_targets(fits_block);
    let fast = block_named(&ir, fast_label);
    assert!(
        !fast.contains(&format!("@{}", symbol::ARENA_CHUNK_BASE)),
        "the fast path must read the chunk base from its slot:
{fast}"
    );
    assert!(
        fast.contains("getelementptr inbounds i8, ptr %arena.base.slot"),
        "the returned pointer must be based on the promoted slot value:
{fast}"
    );

    // The discriminating half: the loads still exist, on the cold edge that
    // needs them. An implementation that simply stopped reading the globals
    // would pass the assertions above and allocate out of a stale chunk. They
    // sit past the slow call's refusal check, in the block it continues into.
    let [_, refusal_passed] = branch_targets(block_named(&ir, slow_label));
    let slow = block_named(&ir, refusal_passed);
    assert!(
        slow.contains(&format!("@{}", symbol::ARENA_CHUNK_BASE))
            && slow.contains(&format!("@{}", symbol::ARENA_CHUNK_END)),
        "the slow path must refill both slots after the runtime swapped the          chunk — without this the fast path keeps a base the runtime replaced:
{slow}"
    );
}
