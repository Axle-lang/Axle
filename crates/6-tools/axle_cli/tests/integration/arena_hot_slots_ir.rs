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

use super::support::{emit_ir, workspace_root};

const SAMPLE: &str = "tests/samples/compile_pass/memory/arena_loop_reads_no_thread_local.axle";

/// The basic block containing `needle`, as one string.
///
/// Blocks are separated by a blank line in LLVM's textual form, so a split on
/// `"\n\n"` is the whole of it — no label parsing and no index arithmetic. The
/// three blocks this test cares about are each named by something only they
/// contain, which is also what keeps the assertions readable.
fn block_with<'a>(ir: &'a str, needle: &str) -> &'a str {
    ir.split("\n\n")
        .find(|b| b.contains(needle))
        .unwrap_or_else(|| panic!("no block contains `{needle}`:\n{ir}"))
}

#[test]
fn arena_fast_path_reads_the_chunk_slots_not_the_globals() {
    let ir = emit_ir(&workspace_root().join(SAMPLE), OptLevel::O1)
        .expect("O1 emit of the arena hot-slot sample");

    // The bump check lives in the block that computes `arena.fits`; the address
    // materialisation lives in `arena.fast`. Neither may touch a thread-local.
    let fits_block = block_with(&ir, "arena.fits");
    assert!(
        !fits_block.contains("@axle_arena_chunk_end"),
        "the bump check must read the cap from its slot, not the thread-local:\n{fits_block}"
    );

    let fast = block_with(&ir, "arena.fast.ptr");
    assert!(
        !fast.contains("@axle_arena_chunk_base"),
        "the fast path must read the chunk base from its slot:\n{fast}"
    );
    assert!(
        fast.contains("getelementptr inbounds i8, ptr %arena.base.slot"),
        "the returned pointer must be based on the promoted slot value:\n{fast}"
    );

    // The discriminating half: the loads still exist, on the cold edge that
    // needs them. An implementation that simply stopped reading the globals
    // would pass the assertions above and allocate out of a stale chunk. They
    // sit past the slow call's refusal check, in the block it continues into.
    let slow = block_with(&ir, "arena.slow.null.ok:");
    assert!(
        slow.contains("@axle_arena_chunk_base") && slow.contains("@axle_arena_chunk_end"),
        "the slow path must refill both slots after the runtime swapped the \
         chunk — without this the fast path keeps a base the runtime replaced:\n{slow}"
    );
}
