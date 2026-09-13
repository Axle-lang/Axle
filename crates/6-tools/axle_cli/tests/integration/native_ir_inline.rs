//! `-O ≥ 1` guard for the native-IR hot-leaf inlining path.
//!
//! `axle_runtime` compiles a handful of self-contained hot leaves
//! (`axle_string_byte_at`, `axle_string_char_count_prefix`,
//! `axle_shared_free`, `axle_string_free`)
//! to standalone LLVM IR (`RUNTIME_NATIVE_*_IR`), which `axle_codegen` folds
//! into the user module as `available_externally` so LLVM inlines them at the
//! call site instead of crossing the opaque `libaxle_runtime.a` boundary. That
//! fold is gated to `-O ≥ 1` host builds (`Compiler::import_native_ir`), so the
//! default `compile_pass` harness (`O1`) never exercises it — this module does.
//!
//! `axle_string_byte_len` is **not** among the canaries. Every Axle-side
//! length read goes through the `__string_byte_len` compiler builtin, which
//! lowers to `gep -8` + `load` + `and` with no call at all, so there is no
//! call site left for the fold to inline — a leaf that inlines is strictly
//! worse than one that was never called. Its runtime symbol survives for the
//! ABI; the leaves above are what still guard the mechanism.
//!
//! A regression here (the leaf blob emptied, the fold gate broken, a symbol
//! renamed out of lockstep) is silent: the program still links and runs against
//! the staticlib body, only slower. So the guard asserts on the **emitted IR**,
//! not just the exit code.

use axle_codegen::OptLevel;

use super::support::{emit_ir, workspace_root};

/// The curated sample calls all three leaves in a loop over a runtime
/// (non-const-foldable) string, so each `call @<leaf>` is genuinely emitted at
/// `O1` and can only vanish at `O3` by inlining.
const SAMPLE: &str = "tests/samples/compile_pass/optimize/native_ir_leaves_inline.axle";

/// The curated sample calls `String.byteAt` and `String.length` in a loop
/// over a runtime (non-const-foldable) string, so `axle_string_byte_at` and
/// `axle_string_char_count_prefix` are genuinely emitted at `O1` and can only
/// vanish at `O3` by inlining.
const BYTE_AT_CHAR_COUNT_SAMPLE: &str =
    "tests/samples/compile_pass/optimize/string_byte_at_char_count_inline.axle";

/// A `Weak<T>` downgrade/upgrade hot loop — `axle_shared_downgrade` and
/// `axle_weak_upgrade` are co-located with `axle_shared_free` in
/// `axle_runtime::mem::shared_obj` (the same `runtime_native_alloc.ll` leaf)
/// and must inline the same way; `axle_weak_decrement` deliberately stays
/// out-of-line (see that module's doc comment) so its count is unaffected.
const WEAK_SAMPLE: &str = "tests/samples/compile_pass/optimize/weak_leaves_inline.axle";

/// Count `call … @<sym>(` occurrences in an LLVM IR text dump.
fn count_calls(ir: &str, sym: &str) -> usize {
    let needle = format!("@{sym}(");
    ir.lines()
        .filter(|l| l.contains("call") && l.contains(&needle))
        .count()
}

/// The native leaves must fold in and inline at `-O3`: the trivial header-read
/// (`axle_string_byte_len`) and the `Shared` drop vanish entirely, and the
/// owned-string drop (`axle_string_free`) is demonstrably
/// reduced (`available_externally` is an inliner hint, so a cold site may
/// remain — but the count must strictly drop, proving the fold is active). If
/// the leaf blob were empty or the fold gate broken, every count would be
/// unchanged from `O1`.
#[test]
fn native_hot_leaves_inline_at_o3() {
    let sample = workspace_root().join(SAMPLE);
    let o1 = emit_ir(&sample, OptLevel::O1).expect("O1 emit");
    let o3 = emit_ir(&sample, OptLevel::O3).expect("O3 emit");

    // Sanity: at O1 (fold gated off) the calls are genuinely emitted, so the
    // O3 comparison below is meaningful rather than vacuous.
    // This sample creates no `Weak<T>`, so `program_weak_free` routes its
    // `Shared` drop through the `axle_shared_dealloc` leaf (not the weak-aware
    // `axle_shared_free`); both are `shared_obj` leaves that fold the same way.
    assert!(
        count_calls(&o1, "axle_shared_dealloc") > 0 && count_calls(&o1, "axle_string_free") > 0,
        "expected the leaf calls to be present at O1 (fold gated off); got \
         shared_dealloc={}, string_free={}",
        count_calls(&o1, "axle_shared_dealloc"),
        count_calls(&o1, "axle_string_free"),
    );
    // The stronger statement, now that no Axle-side caller names it: the leaf
    // has no call site to fold, at any level.
    assert_eq!(
        count_calls(&o1, "axle_string_byte_len"),
        0,
        "no Axle-side path may call the byte-length leaf - the builtin reads \
         the header inline; got {} calls at O1",
        count_calls(&o1, "axle_string_byte_len"),
    );

    let byte_len_o3 = count_calls(&o3, "axle_string_byte_len");
    let shared_dealloc_o3 = count_calls(&o3, "axle_shared_dealloc");
    let string_free_o0 = count_calls(&o1, "axle_string_free");
    let string_free_o3 = count_calls(&o3, "axle_string_free");

    assert_eq!(
        byte_len_o3, 0,
        "no Axle-side path may call the byte-length leaf; got {byte_len_o3} \
         residual calls — the native-IR fold is broken"
    );
    assert_eq!(
        shared_dealloc_o3, 0,
        "axle_shared_dealloc must fully inline at O3 for this sample; got \
         {shared_dealloc_o3} residual calls — the native-IR fold is broken"
    );
    assert!(
        string_free_o3 < string_free_o0,
        "axle_string_free calls must drop O1→O3 (the fold is active); got \
         {string_free_o0}→{string_free_o3}"
    );
}

/// The `Weak<T>` leaves must fold in and inline at `-O3` exactly like the
/// `Shared<T>` free path: `axle_shared_downgrade` / `axle_weak_upgrade` vanish
/// entirely. `axle_weak_decrement` is pinned to an **unchanged** call count —
/// it is defined in `refcount.rs`, not folded into the `shared_obj` leaf, by
/// design (co-locating it would make it byte-identical to `axle_shared_free`
/// post-optimisation and crash `-O ≥ 2`'s `mergefunc` pass on an invalid
/// `available_externally` alias). A regression either way — the fold
/// silently breaking, or `axle_weak_decrement` accidentally starting to
/// inline (signalling the leaf split moved without updating this pin) — is
/// caught here.
#[test]
fn weak_leaves_inline_at_o3_decrement_stays_out_of_line() {
    let sample = workspace_root().join(WEAK_SAMPLE);
    let o1 = emit_ir(&sample, OptLevel::O1).expect("O1 emit");
    let o3 = emit_ir(&sample, OptLevel::O3).expect("O3 emit");

    let downgrade_o0 = count_calls(&o1, "axle_shared_downgrade");
    let upgrade_o0 = count_calls(&o1, "axle_weak_upgrade");
    let decrement_o0 = count_calls(&o1, "axle_weak_decrement");
    assert!(
        downgrade_o0 > 0 && upgrade_o0 > 0 && decrement_o0 > 0,
        "expected the Weak leaf calls to be present at O1 (fold gated off); \
         got downgrade={downgrade_o0}, upgrade={upgrade_o0}, decrement={decrement_o0}"
    );

    let downgrade_o3 = count_calls(&o3, "axle_shared_downgrade");
    let upgrade_o3 = count_calls(&o3, "axle_weak_upgrade");
    let decrement_o3 = count_calls(&o3, "axle_weak_decrement");

    assert_eq!(
        downgrade_o3, 0,
        "axle_shared_downgrade must fully inline at O3; got {downgrade_o3} \
         residual calls — the native-IR fold is broken"
    );
    assert_eq!(
        upgrade_o3, 0,
        "axle_weak_upgrade must fully inline at O3; got {upgrade_o3} residual \
         calls — the native-IR fold is broken"
    );
    assert_eq!(
        decrement_o3, decrement_o0,
        "axle_weak_decrement must stay out-of-line by design (unchanged O1→O3 \
         call count); got {decrement_o0}→{decrement_o3} — if this now inlines, \
         the mergefunc/available_externally collision guard was likely removed"
    );
}

/// `String.byteAt` (`axle_string_byte_at`) and `String.length`
/// (`axle_string_char_count_prefix`, reached through the stdlib's
/// `__stringByteAt` / `__stringLength` wrappers) must fold in and inline at
/// `-O3` exactly like `axle_string_byte_len`: both are pure header + payload
/// reads with no allocation, so nothing pins a residual call the way
/// `axle_string_free`'s allocator crossing does.
#[test]
fn string_byte_at_inlines_char_count_prefix_stays_out_of_line() {
    let sample = workspace_root().join(BYTE_AT_CHAR_COUNT_SAMPLE);
    let o1 = emit_ir(&sample, OptLevel::O1).expect("O1 emit");
    let o3 = emit_ir(&sample, OptLevel::O3).expect("O3 emit");

    // Sanity: at O1 (fold gated off) both calls are genuinely emitted, so the
    // O3 comparison below is meaningful rather than vacuous.
    assert!(
        count_calls(&o1, "axle_string_byte_at") > 0
            && count_calls(&o1, "axle_string_char_count_prefix") > 0,
        "expected the leaf calls to be present at O1 (fold gated off); got \
         byte_at={}, char_count_prefix={}",
        count_calls(&o1, "axle_string_byte_at"),
        count_calls(&o1, "axle_string_char_count_prefix"),
    );

    let byte_at_o3 = count_calls(&o3, "axle_string_byte_at");
    let char_count_prefix_o3 = count_calls(&o3, "axle_string_char_count_prefix");

    // `byte_at` is a straight-line bounds-checked header read — a genuine leaf,
    // folded `available_externally` and fully inlined at O3.
    assert_eq!(
        byte_at_o3, 0,
        "axle_string_byte_at must fully inline at O3 (a bounds-checked header \
         read); got {byte_at_o3} residual calls — the native-IR fold is broken"
    );
    // `char_count_prefix` is a UTF-8 scan LOOP, not a leaf: `rustc -O`
    // auto-vectorises it, and the resulting IR carries attributes newer than
    // the inkwell-linked LLVM's textual parser accepts. It is deliberately
    // left OUT of the fold registry (like `axle_weak_decrement`), so its call
    // stays out-of-line — exactly its cost before T4.1, no regression.
    assert!(
        char_count_prefix_o3 > 0,
        "axle_string_char_count_prefix is intentionally not folded (a \
         vectorising loop, not a leaf); its call must remain out-of-line at O3"
    );
}
