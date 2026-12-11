//! IR-shape gate: a `T[]`-targeted array literal whose elements are all
//! constants is filled by **one block copy** out of a read-only global, and a
//! run with a single non-constant element stays a store per slot.
//!
//! `heap_array_init` allocates the header-bearing buffer in either case, so the
//! two shapes are observationally identical — this is a cost, never a
//! behaviour. That is exactly what makes it worth a gate: the costly shape is
//! the *default* one, and a literal spelled `[0, 0, 2, 0x7d]` in the source
//! costs one address computation and one store per element in every caller of
//! the function that builds it. Nothing about a correct program goes red when
//! the fold stops applying; this is the only thing that notices.
//!
//! Asserted on the module **as codegen wrote it**. The pass pipeline folds a
//! constant run at every opt level, so a post-pipeline module reports the block
//! copy for a literal codegen stored slot by slot — green over precisely the
//! regression the gate exists for. `raw_ir_of` drives the real lexer, parser
//! and sema, so the property is asserted against the front end and not against
//! a hand-built `HirProgram` (see `tests/common/mod.rs`).
//!
//! Both directions are pinned, because refusing and over-claiming fail
//! differently. Refusing the fold is safe — the slot run is correct, only
//! costlier — and the mixed-run case holds that door open, since a gate that
//! demanded a block copy of every literal would be a gate asking codegen to
//! copy bytes it never computed. Claiming the fold on a run whose elements are
//! not all constants would do the same damage from the other side; the
//! all-constant case is what catches a fold claimed too eagerly.

mod common;

use axle_codegen_lowering::labels;

use common::{merged_stdlib_metadata, raw_ir_of};

/// A literal every one of whose elements is a constant.
const CONSTANT_RUN: &str = r#"
fn main() : i32 {
    let xs : i32[] = [11, 22, 33, 44, 55];
    return xs[0] + xs[4];
}
"#;

/// The same literal with one element a loop's induction variable supplies: a
/// value only the run knows, so no fold can make the run constant. Not a call —
/// a call may raise, and a literal with a raising element binds its buffer to a
/// name before filling it, which is a different shape from the one pinned here.
const MIXED_RUN: &str = r#"
fn main() : i32 {
    var total : i32 = 0;
    for (i of 0..3) {
        let xs : i32[] = [11, i, 33, 44, 55];
        total = total + xs[1] + xs[4];
    }
    return total;
}
"#;

/// Both sources spell the same five-element literal, so each expects exactly
/// five of whichever fill shape it is about.
const ELEMENT_COUNT: usize = 5;

/// The global-name prefix `heap_array_init` numbers its read-only runs under,
/// read off the factory so renaming the family moves the gate with it rather
/// than leaving it scanning for a spelling nothing emits any more.
fn const_array_global_prefix() -> String {
    let sample = labels::ll_const_array_global(0);
    let stripped = sample.trim_end_matches(|c: char| c.is_ascii_digit());
    assert!(
        stripped.len() < sample.len(),
        "ll_const_array_global must end in its id — the gate keys on the prefix \
         and cannot tell a run global from any other `.arr.` symbol without it: \
         {sample:?}"
    );
    stripped.to_string()
}

/// The definition of every read-only run global the module carries.
fn run_global_definitions(ir: &str) -> Vec<&str> {
    let prefix = const_array_global_prefix();
    ir.lines()
        .filter(|l| l.starts_with('@') && l.contains('=') && l.contains(&prefix))
        .collect()
}

/// Every block copy that reads a run global. The `declare` of the intrinsic
/// names no global, so it is not collected here.
fn block_copies_from_run_global(ir: &str) -> Vec<&str> {
    let prefix = const_array_global_prefix();
    ir.lines()
        .filter(|l| l.contains("llvm.memcpy") && l.contains(&prefix))
        .collect()
}

/// The `i`-th element's address computation as the slot loop writes it, derived
/// from the label factory the loop itself calls.
fn slot_store_line(i: usize) -> String {
    format!("%{} = getelementptr", labels::ll_array_elem(i))
}

fn slot_store_lines(ir: &str) -> Vec<&str> {
    (0..ELEMENT_COUNT)
        .flat_map(|i| {
            let wanted = slot_store_line(i);
            ir.lines().filter(move |l| l.contains(&wanted))
        })
        .collect()
}

#[test]
fn test_heap_array_literal_all_constant_fills_by_block_copy() {
    let meta = merged_stdlib_metadata();
    let ir = raw_ir_of(CONSTANT_RUN, &meta).expect("the all-constant literal must reach codegen");

    let globals = run_global_definitions(&ir);
    assert_eq!(
        globals.len(),
        1,
        "an all-constant run is one value and must land in one global: {globals:#?}"
    );
    let global = globals[0];
    for attribute in ["private", "unnamed_addr", "constant"] {
        assert!(
            global.contains(attribute),
            "the run global must be `{attribute}`: `unnamed_addr` is what lets \
             the linker fold two runs of equal bytes, `constant` is what lets \
             the pass pipeline see through the copy: {global}"
        );
    }

    let copies = block_copies_from_run_global(&ir);
    assert_eq!(
        copies.len(),
        1,
        "the fill is one block copy, not one per element: {copies:#?}"
    );

    let slots = slot_store_lines(&ir);
    assert!(
        slots.is_empty(),
        "a folded run leaves no per-element address computation behind: {slots:#?}"
    );
}

#[test]
fn test_heap_array_literal_one_non_constant_stores_slot_by_slot() {
    let meta = merged_stdlib_metadata();
    let ir = raw_ir_of(MIXED_RUN, &meta).expect("the mixed literal must reach codegen");

    let copies = block_copies_from_run_global(&ir);
    assert!(
        copies.is_empty(),
        "a run the kernel will not fold into a constant array must not be \
         copied out of one: {copies:#?}"
    );
    assert!(
        run_global_definitions(&ir).is_empty(),
        "a refused fold must not leave an unused global behind"
    );

    let slots = slot_store_lines(&ir);
    assert_eq!(
        slots.len(),
        ELEMENT_COUNT,
        "every slot of a refused fold is written by its own address \
         computation: {slots:#?}"
    );
}
