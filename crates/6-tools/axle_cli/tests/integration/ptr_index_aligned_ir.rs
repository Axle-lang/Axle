//! IR-text guard: a raw index states the alignment sema proved for its address,
//! and only where sema proved one.
//!
//! `p[k]` addresses `p + k·sizeof(T)`, so it is a multiple of the alignment `p`
//! itself carries — the step is a multiple of `T`'s own alignment whatever `k`
//! is. A `ptr<i64>` built from the address of an `i64` binding carries 8; the
//! same access through a parameter carries nothing, because a parameter's
//! alignment is the caller's to know. The claim is sema's
//! (`hir_analyses::access_bytes`), carried on the access's `AccessBytes` and
//! read by codegen, which derives none of it.
//!
//! The sample holds both halves in one module, because a rule stated as a
//! constant would pass half of this: a guard that found `align 8` everywhere
//! would miss the parameter's access losing its proof, and one that found
//! `align 1` everywhere would miss the proof being made.
//!
//! Read on the **raw** `-O0` module: above `-O0` LLVM infers alignment of its
//! own, and the figure this guard reads would no longer be the one sema
//! stamped.

use axle_codegen::OptLevel;

use super::support::{emit_ir_raw, function_body, workspace_root};

const SAMPLE: &str = "tests/samples/compile_pass/unsafe/ptr_index_aligned.axle";

/// The alignment an instruction line states, read off its `align` operand
/// rather than searched for as a substring: an SSA name may spell `align` too,
/// and only the operand is the claim.
fn stated_alignment(line: &str) -> Option<u32> {
    let (_, rest) = line.split_once(" align ")?;
    rest.split([',', ' ']).next()?.parse().ok()
}

/// The accesses of `function` that went through its index path: the load
/// `labels::LL_IDX_LOAD` names, and the store whose address is the GEP
/// `labels::LL_UNBOUNDED_INDEX_GEP` names. A raw pointer carries no length, so
/// its address is always the unbounded one, whichever side of the `=` it is on.
///
/// Line-anchored on purpose: a register may be called `align` or `idx.load`,
/// so a pattern searched for anywhere in the line over-counts.
fn indexed_accesses<'a>(ir: &'a str, function: &str) -> Vec<&'a str> {
    let body = function_body(ir, function);
    body.lines()
        .map(str::trim)
        .filter(|l| {
            (l.starts_with("%idx.load") && l.contains("= load i64"))
                || (l.starts_with("store i64 ") && l.contains("ptr %idx.unbounded"))
        })
        .collect()
}

/// The proven half: `p[0]` on the `ptr<i64>` bound to a binding's address
/// states the 8 the binding gives it.
#[test]
fn test_index_through_a_slot_address_states_the_proven_alignment() {
    let ir = emit_ir_raw(&workspace_root().join(SAMPLE), OptLevel::O0)
        .expect("O0 emit of the aligned raw index sample");
    let accesses = indexed_accesses(&ir, "main");
    assert!(
        accesses.len() >= 2,
        "`main` reads and writes through a `ptr<i64>`, so both accesses must \
         reach emission: {accesses:#?}"
    );
    assert!(
        accesses.iter().all(|a| stated_alignment(a) == Some(8)),
        "an `i64` binding's address is a multiple of 8, and the index steps by \
         whole `i64`s, so both the load and the store state it: {accesses:#?}"
    );
}

/// The unproven half: the same access through a parameter states nothing, so
/// the guard above is not passing on a rule that stamps every raw index.
#[test]
fn test_index_through_a_parameter_states_no_alignment() {
    let ir = emit_ir_raw(&workspace_root().join(SAMPLE), OptLevel::O0)
        .expect("O0 emit of the aligned raw index sample");
    let accesses = indexed_accesses(&ir, "readThrough");
    assert!(
        !accesses.is_empty(),
        "`readThrough` indexes its `ptr<i64>` parameter, so its access must \
         reach emission:\n{ir}"
    );
    assert!(
        accesses.iter().all(|a| stated_alignment(a) == Some(1)),
        "a parameter's address is the caller's to know, so nothing proves it \
         aligned: {accesses:#?}"
    );
}
