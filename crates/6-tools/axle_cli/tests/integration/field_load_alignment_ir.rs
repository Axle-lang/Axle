//! IR-text guard: the `!align` a pointer field load carries is the alignment
//! its **handle kind** proves, and that is the kind's — never the field's.
//!
//! `!align` metadata on a load describes the pointer the load returns, so the
//! only question is what the returned handle's kind promises about the address
//! it holds. A `Shared<T>` handle points behind a 16-byte refcount header in a
//! block the shared allocator aligns to 16, so it is a multiple of 16 whatever
//! the payload asks for. A `string` handle may address a literal or a foreign
//! buffer, so it promises nothing and states no alignment. The verdict is
//! `HirType::loaded_pointer_alignment`; codegen reads it (`load_with`) and
//! derives nothing.
//!
//! The two reads sit in one `main` so a fix applied by claiming the same
//! alignment on every pointer load — or by dropping the metadata everywhere —
//! reddens one of the two assertions rather than passing.
//!
//! The guard reads the raw `-O0` module: above `-O0` the handles are folded
//! into their slots and the loads the metadata rides on no longer exist.

use axle_codegen::OptLevel;

use super::support::{emit_ir_raw, function_body, workspace_root};

const SAMPLE: &str =
    "tests/samples/compile_pass/classes/field_load_alignment_follows_the_handle_kind.axle";

/// The metadata id a line attaches as `!align`, e.g. `!7` out of `, !align !7`.
fn align_id(line: &str) -> Option<&str> {
    let rest = &line[line.find("!align ")? + "!align ".len()..];
    Some(rest.split([',', ' ']).next().unwrap_or(rest))
}

/// `true` when `ir` defines the metadata node `id` as a claim of `bytes` bytes.
fn align_node_states(ir: &str, id: &str, bytes: u64) -> bool {
    let node = format!("{id} = !{{i64 {bytes}}}");
    ir.lines().any(|l| l.trim() == node)
}

#[test]
fn test_a_field_load_states_the_alignment_its_handle_kind_proves() {
    let sample = workspace_root().join(SAMPLE);
    let ir = emit_ir_raw(&sample, OptLevel::O0).expect("O0 emit of the handle-alignment sample");
    let main = function_body(&ir, "main");

    // The handle field reads lower through `mem::field` → `load_with`, and both
    // name their load with `LL_FIELD_LOAD` at a pointer width.
    let loads: Vec<&str> = main
        .lines()
        .map(str::trim)
        .filter(|l| l.contains("f.load") && l.contains("= load ptr"))
        .collect();
    assert!(
        !loads.is_empty(),
        "the sample must read a handle field through a load, or this guard reads \
         nothing:\n{main}"
    );

    // No handle field load may state an alignment other than the 16 a `Shared`
    // handle proves: a `string` handle promises none, and a figure the kind does
    // not support is a claim nothing made. Which kind earns one is sema's, read
    // here and never re-derived.
    for load in &loads {
        let Some(id) = align_id(load) else {
            continue;
        };
        assert!(
            align_node_states(&ir, id, 16),
            "a handle field load may only state the 16-byte alignment a `Shared` \
             handle proves: {load}"
        );
    }

    assert!(
        loads
            .iter()
            .any(|l| align_id(l).is_some_and(|id| align_node_states(&ir, id, 16))),
        "the `Shared` handle load must state its proven 16-byte alignment — the \
         handle points behind a 16-byte header in a 16-aligned block:\n{main}"
    );
}
