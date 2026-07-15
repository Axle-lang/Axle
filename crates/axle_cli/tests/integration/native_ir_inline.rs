//! `-O ≥ 1` guard for the native-IR hot-leaf inlining path.
//!
//! `axle_runtime` compiles a handful of self-contained hot leaves
//! (`axle_string_byte_len`, `axle_shared_free`, `axle_string_free`) to
//! standalone LLVM IR (`RUNTIME_NATIVE_*_IR`), which `axle_codegen` folds into
//! the user module as `available_externally` so LLVM inlines them at the call
//! site instead of crossing the opaque `libaxle_runtime.a` boundary. That fold
//! is gated to `-O ≥ 1` host builds (`Compiler::import_native_ir`), so the
//! default `compile_pass` harness (`O0`) never exercises it — this module does.
//!
//! A regression here (the leaf blob emptied, the fold gate broken, a symbol
//! renamed out of lockstep) is silent: the program still links and runs against
//! the staticlib body, only slower. So the guard asserts on the **emitted IR**,
//! not just the exit code.

use super::support::workspace_root;
use axle_cli::pipeline::{compile_emit_with_opts, EmitKind, PipelineOptions};
use axle_codegen::OptLevel;

/// The curated sample calls all three leaves in a loop over a runtime
/// (non-const-foldable) string, so each `call @<leaf>` is genuinely emitted at
/// `O0` and can only vanish at `O3` by inlining.
const SAMPLE: &str = "tests/samples/compile_pass/optimize/native_ir_leaves_inline.axle";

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

/// Emit `sample`'s LLVM IR at `opt` and return it as text.
fn emit_ir(sample: &std::path::Path, opt: OptLevel) -> Result<String, String> {
    let source =
        std::fs::read_to_string(sample).map_err(|e| format!("read {}: {e}", sample.display()))?;
    let out_dir = std::env::temp_dir().join("axle_native_ir_inline");
    let _ = std::fs::create_dir_all(&out_dir);
    let out = out_dir.join(format!("leaves_{}_{opt:?}.ll", std::process::id()));
    let opts = PipelineOptions {
        opt_level: opt,
        ..Default::default()
    };
    compile_emit_with_opts(
        &source,
        &sample.to_string_lossy(),
        &out.to_string_lossy(),
        EmitKind::Llvm,
        opts,
    )
    .map_err(|()| format!("{opt:?} emit failed for {}", sample.display()))?;
    let ir = std::fs::read_to_string(&out).map_err(|e| format!("read IR: {e}"))?;
    let _ = std::fs::remove_file(&out);
    Ok(ir)
}

/// The native leaves must fold in and inline at `-O3`: the trivial header-read
/// (`axle_string_byte_len`) and the `Shared` drop (`axle_shared_free`) vanish
/// entirely, and the owned-string drop (`axle_string_free`) is demonstrably
/// reduced (`available_externally` is an inliner hint, so a cold site may
/// remain — but the count must strictly drop, proving the fold is active). If
/// the leaf blob were empty or the fold gate broken, every count would be
/// unchanged from `O0`.
#[test]
fn native_hot_leaves_inline_at_o3() {
    let sample = workspace_root().join(SAMPLE);
    let o0 = emit_ir(&sample, OptLevel::O0).expect("O0 emit");
    let o3 = emit_ir(&sample, OptLevel::O3).expect("O3 emit");

    // Sanity: at O0 (fold gated off) the calls are genuinely emitted, so the
    // O3 comparison below is meaningful rather than vacuous.
    assert!(
        count_calls(&o0, "axle_string_byte_len") > 0
            && count_calls(&o0, "axle_shared_free") > 0
            && count_calls(&o0, "axle_string_free") > 0,
        "expected the leaf calls to be present at O0 (fold gated off); got \
         byte_len={}, shared_free={}, string_free={}",
        count_calls(&o0, "axle_string_byte_len"),
        count_calls(&o0, "axle_shared_free"),
        count_calls(&o0, "axle_string_free"),
    );

    let byte_len_o3 = count_calls(&o3, "axle_string_byte_len");
    let shared_free_o3 = count_calls(&o3, "axle_shared_free");
    let string_free_o0 = count_calls(&o0, "axle_string_free");
    let string_free_o3 = count_calls(&o3, "axle_string_free");

    assert_eq!(
        byte_len_o3, 0,
        "axle_string_byte_len must fully inline at O3 (a trivial header read); \
         got {byte_len_o3} residual calls — the native-IR fold is broken"
    );
    assert_eq!(
        shared_free_o3, 0,
        "axle_shared_free must fully inline at O3 for this sample; got \
         {shared_free_o3} residual calls — the native-IR fold is broken"
    );
    assert!(
        string_free_o3 < string_free_o0,
        "axle_string_free calls must drop O0→O3 (the fold is active); got \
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
    let o0 = emit_ir(&sample, OptLevel::O0).expect("O0 emit");
    let o3 = emit_ir(&sample, OptLevel::O3).expect("O3 emit");

    let downgrade_o0 = count_calls(&o0, "axle_shared_downgrade");
    let upgrade_o0 = count_calls(&o0, "axle_weak_upgrade");
    let decrement_o0 = count_calls(&o0, "axle_weak_decrement");
    assert!(
        downgrade_o0 > 0 && upgrade_o0 > 0 && decrement_o0 > 0,
        "expected the Weak leaf calls to be present at O0 (fold gated off); \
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
        "axle_weak_decrement must stay out-of-line by design (unchanged O0→O3 \
         call count); got {decrement_o0}→{decrement_o3} — if this now inlines, \
         the mergefunc/available_externally collision guard was likely removed"
    );
}
