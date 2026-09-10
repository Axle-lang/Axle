//! Structural guard for the refcount inc/dec null-check elision
//! (`axle_codegen::hir_codegen::alloc::refcount::PointerNullability`).
//!
//! A `Shared<T>` operand is non-null by construction (never `Nullable`),
//! so its `RefcountInc` / `RefcountDec` lowering skips the guarded
//! `is_null` branch entirely; a `Nullable<Shared<T>>` operand (reachable
//! through `Weak::upgrade`) keeps it. Both shapes are exercised at `-O1`
//! (the elision is a codegen-shape decision, not an optimisation pass —
//! it must hold even unoptimised), so this guard asserts on the
//! **emitted IR**: a regression here (the elision firing on a nullable
//! operand, or never firing on a non-null one) is otherwise silent — the
//! program still runs correctly either way, just with an extra branch or,
//! in the miscompile direction, a crash only a null-valued run would hit.

use axle_codegen::OptLevel;

use super::support::{emit_ir, workspace_root};

/// Every alias/drop of `a` (`Shared<Counter>`, never `Nullable`) is a
/// provably non-null inc/dec.
const NON_NULL_SAMPLE: &str =
    "tests/samples/compile_pass/memory/shared_nonnull_refcount_elided_check.axle";

/// `r2 = r` aliases a `Nullable<Shared<Cell>>` recovered from
/// `Weak::upgrade` — the inc/dec here must stay null-checked.
const NULLABLE_SAMPLE: &str =
    "tests/samples/compile_pass/memory/s08_nullable_shared_alias_no_double_free.axle";

/// `true` if the IR text contains the guarded null-check machinery for
/// the given inc/dec direction (`"inc"` or `"dec"`) — the `rc.<dir>.null`
/// comparison value and its `rc.<dir>.do` split-block label, emitted only
/// by `PointerNullability::MaybeNull` (see `refcount.rs`).
fn has_null_guard(ir: &str, dir: &str) -> bool {
    ir.contains(&format!("rc.{dir}.null")) || ir.contains(&format!("rc.{dir}.do"))
}

/// A `Shared<T>` (never `Nullable`) inc/dec carries no `is_null` branch at
/// `-O1` — `PointerNullability::of` reads `HeapShared(_)` off the operand's
/// static type and elides the guard outright, not merely optimising it away.
#[test]
fn nonnull_shared_incdec_has_no_null_guard_at_o0() {
    let sample = workspace_root().join(NON_NULL_SAMPLE);
    let ir = emit_ir(&sample, OptLevel::O1).expect("O1 emit");

    assert!(
        !has_null_guard(&ir, "inc"),
        "a Shared<T> (never Nullable) RefcountInc must carry no null guard \
         at O1; got:\n{ir}"
    );
    assert!(
        !has_null_guard(&ir, "dec"),
        "a Shared<T> (never Nullable) RefcountDec must carry no null guard \
         at O1; got:\n{ir}"
    );
}

/// A `Nullable<Shared<T>>` inc/dec (the `Weak::upgrade` recovery path)
/// keeps the guarded `is_null` branch at `-O1` — the elision must not
/// fire on an operand that can genuinely be null.
#[test]
fn nullable_shared_incdec_keeps_null_guard_at_o0() {
    let sample = workspace_root().join(NULLABLE_SAMPLE);
    let ir = emit_ir(&sample, OptLevel::O1).expect("O1 emit");

    assert!(
        has_null_guard(&ir, "inc"),
        "a Nullable<Shared<T>> RefcountInc (the `r2 = r` alias) must keep \
         the null guard at O1; got:\n{ir}"
    );
    assert!(
        has_null_guard(&ir, "dec"),
        "a Nullable<Shared<T>> RefcountDec must keep the null guard at O1; \
         got:\n{ir}"
    );
}
