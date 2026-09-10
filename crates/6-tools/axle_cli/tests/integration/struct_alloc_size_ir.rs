//! IR-text guard: a `new T()` allocation asks for a byte *literal*.
//!
//! inkwell spells `sizeof(%T)` as a constant expression —
//! `ptrtoint (ptr getelementptr (%T, ptr null, i32 1) to i64)`. It is the
//! right value and the wrong operand, and it costs twice.
//!
//! It survives. Nothing in the `-O1` pipeline folds a constant expression,
//! so the allocation ships as an unevaluated `getelementptr`-on-null rather
//! than a number, once per `new T()` and twice per arena site (the bump
//! `add` and the slow-path argument).
//!
//! And it hides the number from the emitter itself. `emit_libc_malloc`
//! attaches `dereferenceable_or_null(N)` only when it can read a count off
//! the size operand, and `get_zero_extended_constant()` answers `None` for a
//! constant expression — so the array path earned the attribute from its
//! folded byte total while the struct path, allocating a size known since
//! `decl_types`, silently declined it. The two halves of this guard are
//! therefore the same fact seen from both ends: the expression is gone, and
//! the attribute it was suppressing is present.

use axle_codegen::OptLevel;

use super::support::{emit_ir, workspace_root};

const SAMPLE: &str =
    "tests/samples/compile_pass/l6_returned_object_is_dereferenceable_to_its_size.axle";

/// The corpus-wide statement of the same property: no module in
/// `tests/bench` may ship an unevaluated size expression. It catches the
/// element-size sites the single-sample test above cannot see — an array of a
/// *composite* element takes a different path, and its size reaches the
/// `mul` as a factor rather than as the whole byte count.
#[test]
fn no_bench_module_ships_a_size_constant_expression() {
    for sample in [
        "tests/bench/algorithms/lru_cache/lru_cache.axle",
        "tests/bench/collections/hashmap_string_owned/hashmap_string_owned.axle",
        "tests/bench/memory/arena_micro/arena_micro.axle",
    ] {
        let ir = emit_ir(&workspace_root().join(sample), OptLevel::O1)
            .unwrap_or_else(|e| panic!("O1 emit {sample}: {e}"));
        assert_eq!(
            ir.matches("ptrtoint (ptr getelementptr").count(),
            0,
            "{sample} ships an unevaluated size expression"
        );
    }
}

#[test]
fn struct_allocation_size_is_a_literal_not_a_constant_expression() {
    let ir = emit_ir(&workspace_root().join(SAMPLE), OptLevel::O1)
        .expect("O1 emit of the returned-object sample");

    assert_eq!(
        ir.matches("ptrtoint (ptr getelementptr").count(),
        0,
        "an allocation size must reach the module as a number, not as an \
         unevaluated `getelementptr`-on-null:\n{ir}"
    );
    // The discriminating half. Dropping the expression is only worth doing
    // because the number becomes readable: assert the attribute that
    // readability unlocks, on the very `malloc` that used to decline it.
    assert!(
        ir.contains("dereferenceable_or_null(8) ptr @malloc(i64 8)"),
        "a `new Point()` allocates a literal 8 bytes and must claim them — \
         the attribute is what a readable size operand buys:\n{ir}"
    );
}
