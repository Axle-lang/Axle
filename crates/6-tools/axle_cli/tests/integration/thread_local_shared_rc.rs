//! IR-text guard for the thread-local `Shared<T>` refcount promotion
//! (`axle_sema_passes::hir_analyses::thread_locality`).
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
//! so this guards the emitted IR shape directly, sharing the O1-vs-O3
//! [`super::support::emit_ir`] engine with `native_ir_inline`.
//!
//! The strong-count GEP offset is `-16` (`SHARED_HEADER_SIZE`); the
//! runtime's own weak-count decrement (`axle_shared_free`, GEP `-12`) is
//! unconditionally atomic regardless of a class's thread-locality (out of
//! scope for this analysis — only the strong count changes shape), so the
//! assertions below key on the `-16` GEP specifically rather than a bare
//! `atomicrmw` substring count.

use axle_codegen::OptLevel;

use super::support::{emit_ir, workspace_root};

const NO_SPAWN_SAMPLE: &str =
    "tests/samples/compile_pass/optimize/shared_rc_thread_local_no_spawn.axle";
const SPAWN_SAMPLE: &str =
    "tests/samples/compile_pass/optimize/shared_rc_thread_local_spawn_escapes.axle";
const BEHIND_A_TRAIT_SAMPLE: &str =
    "tests/samples/compile_pass/concurrency/shared_behind_a_launched_trait_is_counted_atomically.axle";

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
/// plain `load`/`add`-or-`sub`/`store`, at both `O1` (no LLVM-level
/// inlining folds anything in) and `O3`.
#[test]
fn test_thread_local_class_strong_count_never_atomic() {
    let sample = workspace_root().join(NO_SPAWN_SAMPLE);
    for opt in [OptLevel::O1, OptLevel::O3] {
        let ir = emit_ir(&sample, opt).expect("emit IR");
        assert!(
            !has_strong_count_atomicrmw(&ir),
            "{opt:?}: a thread-local class's strong count must never use \
             atomicrmw — the thread_locality promotion regressed"
        );
    }
}

/// `Node` is handed to another thread via `spawn`: the strong count must
/// stay on the atomic path at both `O1` and `O3`.
#[test]
fn test_spawn_escaping_class_strong_count_stays_atomic() {
    let sample = workspace_root().join(SPAWN_SAMPLE);
    for opt in [OptLevel::O1, OptLevel::O3] {
        let ir = emit_ir(&sample, opt).expect("emit IR");
        assert!(
            has_strong_count_atomicrmw(&ir),
            "{opt:?}: a class passed across spawn must keep the atomic \
             strong-count path — got no atomicrmw on the -16 GEP"
        );
    }
}

/// The launch sees only a trait; the class behind it holds the `Shared<Table>`
/// both threads count. `Table` is in no type that crosses the launch, and its
/// strong count must still be atomic: read off the declared types alone, it was
/// plain, and the two threads tore it.
#[test]
fn test_class_held_behind_a_launched_trait_keeps_the_atomic_strong_count() {
    let sample = workspace_root().join(BEHIND_A_TRAIT_SAMPLE);
    for opt in [OptLevel::O1, OptLevel::O3] {
        let ir = emit_ir(&sample, opt).expect("emit IR");
        assert!(
            has_strong_count_atomicrmw(&ir),
            "{opt:?}: a class an implementer of a launched trait holds through a \
             shared handle must keep the atomic strong-count path"
        );
    }
}
