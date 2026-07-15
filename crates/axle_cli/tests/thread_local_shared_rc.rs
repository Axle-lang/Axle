//! IR-text guard for the thread-local `Shared<T>` refcount promotion
//! (`axle_sema::hir_analyses::thread_locality`).
//!
//! `Node` in `shared_rc_thread_local_no_spawn.axle` never crosses a
//! `spawn`, so its strong-count `RefcountInc`/`RefcountDec` must lower to
//! a plain `load`/`add`-or-`sub`/`store` — no `atomicrmw` on the strong
//! field, no last-drop `fence`. `Node` in
//! `shared_rc_thread_local_spawn_escapes.axle` has the identical
//! chain-churn shape, but a `spawn` hands a `Shared<Node>` handle to
//! another thread, so it must stay on the atomic path. A regression here
//! (the analysis stops promoting, or wrongly promotes an escaping class)
//! is silent at the source level — both samples still compile and run —
//! so this guards the emitted IR shape directly, mirroring
//! `native_ir_inline.rs`'s O0-vs-O3 IR-text pattern.
//!
//! The strong-count GEP offset is `-16` (`SHARED_HEADER_SIZE`); the
//! runtime's own weak-count decrement (`axle_shared_free`, GEP `-12`) is
//! unconditionally atomic regardless of a class's thread-locality (out of
//! scope for this analysis — only the strong count changes shape), so the
//! assertions below key on the `-16` GEP specifically rather than a bare
//! `atomicrmw` substring count.

use axle_cli::pipeline::{compile_emit_with_opts, EmitKind, PipelineOptions};
use axle_codegen::OptLevel;

const NO_SPAWN_SAMPLE: &str =
    "tests/samples/compile_pass/optimize/shared_rc_thread_local_no_spawn.axle";
const SPAWN_SAMPLE: &str =
    "tests/samples/compile_pass/optimize/shared_rc_thread_local_spawn_escapes.axle";

/// Repository root, mirroring `integration/support.rs::workspace_root`
/// (this file is a standalone test binary outside the `integration`
/// module tree, so it can't import that helper directly).
fn workspace_root() -> std::path::PathBuf {
    let mut dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    dir.pop();
    dir.pop();
    dir
}

/// Emit `sample`'s LLVM IR at `opt` and return it as text.
fn emit_ir(sample: &std::path::Path, opt: OptLevel) -> String {
    let source = std::fs::read_to_string(sample)
        .unwrap_or_else(|e| panic!("read {}: {e}", sample.display()));
    let out_dir = std::env::temp_dir().join("axle_thread_local_shared_rc");
    let _ = std::fs::create_dir_all(&out_dir);
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let out = out_dir.join(format!(
        "{}_{:?}_{}_{nonce}.ll",
        sample.file_stem().and_then(|s| s.to_str()).unwrap_or("s"),
        opt,
        std::process::id()
    ));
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
    .unwrap_or_else(|()| panic!("{opt:?} emit failed for {}", sample.display()));
    let ir = std::fs::read_to_string(&out).unwrap_or_else(|e| panic!("read IR: {e}"));
    let _ = std::fs::remove_file(&out);
    ir
}

/// `true` when the strong-count field (GEP offset `-16`, immediately
/// followed by an `atomicrmw`) is touched anywhere in `ir`. Scoped to the
/// strong count specifically — `axle_shared_free`'s weak-count `-12` GEP
/// is unconditionally atomic and must not confuse this assertion.
fn has_strong_count_atomicrmw(ir: &str) -> bool {
    let lines: Vec<&str> = ir.lines().collect();
    for (i, line) in lines.iter().enumerate() {
        if line.contains("getelementptr") && line.contains("i64 -16") {
            // The strong-count pointer this GEP just computed; look at the
            // next couple of lines for the atomic or plain op on it.
            if lines[i + 1..i + 3.min(lines.len() - i)]
                .iter()
                .any(|l| l.contains("atomicrmw"))
            {
                return true;
            }
        }
    }
    false
}

/// `Node` never crosses a `spawn`: every strong-count inc/dec must be a
/// plain `load`/`add`-or-`sub`/`store`, at both `O0` (no LLVM-level
/// inlining folds anything in) and `O3`.
#[test]
fn test_thread_local_class_strong_count_never_atomic() {
    let sample = workspace_root().join(NO_SPAWN_SAMPLE);
    for opt in [OptLevel::O0, OptLevel::O3] {
        let ir = emit_ir(&sample, opt);
        assert!(
            !has_strong_count_atomicrmw(&ir),
            "{opt:?}: a thread-local class's strong count must never use \
             atomicrmw — the thread_locality promotion regressed"
        );
    }
}

/// `Node` is handed to another thread via `spawn`: the strong count must
/// stay on the atomic path at both `O0` and `O3`.
#[test]
fn test_spawn_escaping_class_strong_count_stays_atomic() {
    let sample = workspace_root().join(SPAWN_SAMPLE);
    for opt in [OptLevel::O0, OptLevel::O3] {
        let ir = emit_ir(&sample, opt);
        assert!(
            has_strong_count_atomicrmw(&ir),
            "{opt:?}: a class passed across spawn must keep the atomic \
             strong-count path — got no atomicrmw on the -16 GEP"
        );
    }
}
