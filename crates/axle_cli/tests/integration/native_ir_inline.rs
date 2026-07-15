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
