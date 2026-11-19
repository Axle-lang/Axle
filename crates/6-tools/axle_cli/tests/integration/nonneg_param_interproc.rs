//! IR + exit-code guard for the interprocedural parameter non-negativity stamp
//! (`hir_analyses::nonneg_params`).
//!
//! `range` analyses each function in isolation, so a helper's parameter is
//! unconstrained on its own and every internal `/` / `%` stays signed.
//! `nonneg_params` seeds a fully-visible free function's integer parameters
//! with the join of their proven call-site argument intervals and re-runs
//! `range`, so a division non-negative *only through the parameter* lowers
//! unsigned. Because unsigned and signed division coincide on non-negative
//! operands, a regression is invisible to the run-only corpus (both exit 0).
//! This asserts on the emitted IR instead.
//!
//! - `nonneg_param_isqrt`: every division in the (LLVM-inlined) `isqrt` kernel
//!   must be unsigned at -O1 — the two `/2` as bare `lshr`, `n / x` as `udiv`,
//!   with no `sdiv` and no `ashr ..., 63` sign-correction anywhere. Without the
//!   pass they would all be signed, so the assertion fails without the fix.
//! - `nonneg_param_ir_probe`: two structurally identical `v / 2` helpers, one
//!   fed only non-negative runtime values (stamped → `lshr`), one fed a value
//!   ranging negative (unstamped → signed `ashr ..., 63`). The unstamped half
//!   is the non-vacuity control: it stays signed with or without the fix, while
//!   the stamped half flips.

use std::process;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{self, SystemTime};
use std::{env, fs};

use axle_cli::pipeline::{compile_to_binary_with_opts, PipelineOptions};
use axle_codegen::OptLevel;

use super::run::{run_under_watchdog, RunOutcome, RUN_TIMEOUT};
use super::scratch::ScratchExe;
use super::support::{emit_ir, emit_ir_raw, workspace_root};

/// Joined to the clock in a scratch name: two tests of one process can read the
/// same nanosecond, and would then write and read each other's file.
static SCRATCH_SEQUENCE: AtomicU64 = AtomicU64::new(0);

fn count(ir: &str, needle: &str) -> usize {
    ir.matches(needle).count()
}

/// A bare unsigned `/2` (single `lshr`) — the shape the sign-correcting signed
/// sequence (`ashr ..., 63; lshr ..., 63; add; ashr ..., 1`) never produces.
fn lshr_by_one(ir: &str) -> usize {
    ir.lines()
        .filter(|l| l.contains("lshr i64") && l.trim_end().ends_with(", 1"))
        .count()
}

/// The signed-`/2` sign-correction shift (`ashr ..., 63`) — present only when
/// the divisor's operand was lowered signed.
fn ashr_by_63(ir: &str) -> usize {
    ir.lines()
        .filter(|l| l.contains("ashr i64") && l.trim_end().ends_with(", 63"))
        .count()
}

#[test]
fn isqrt_param_divisions_lower_unsigned_at_o0() {
    let sample =
        workspace_root().join("tests/samples/compile_pass/optimize/nonneg_param_isqrt.axle");
    let o1 = emit_ir(&sample, OptLevel::O1).expect("O1 emit");

    // The interprocedural seed of `n` proves every isqrt division non-negative.
    assert!(
        count(&o1, "udiv i64") >= 1,
        "the loop `n / x` must be `udiv` once `n` is seeded non-negative:\n{o1}"
    );
    assert_eq!(
        count(&o1, "sdiv i64"),
        0,
        "no isqrt division may stay `sdiv` after the interprocedural stamp:\n{o1}"
    );
    assert_eq!(
        ashr_by_63(&o1),
        0,
        "the two `/2` must be bare `lshr`, with no signed sign-correction:\n{o1}"
    );
    assert!(
        lshr_by_one(&o1) >= 2,
        "both the entry `(x+1)/2` and the loop-carried `(x+n/x)/2` must be `lshr`:\n{o1}"
    );
}

#[test]
fn unstamped_param_division_stays_signed_at_o0() {
    let sample =
        workspace_root().join("tests/samples/compile_pass/optimize/nonneg_param_ir_probe.axle");
    let o1 = emit_ir(&sample, OptLevel::O1).expect("O1 emit");

    // `pos` (non-negative call sites) is stamped → one bare `lshr` `/2`.
    // `mix` (a call site ranging negative) is NOT stamped → one signed `/2`
    // carrying the `ashr ..., 63` sign-correction. The second is the
    // non-vacuity control: it must stay signed, proving the guard does not
    // over-stamp; the first must be unsigned, proving the stamp fires.
    assert_eq!(
        lshr_by_one(&o1),
        1,
        "exactly the stamped `pos` division must be a bare `lshr`:\n{o1}"
    );
    assert_eq!(
        ashr_by_63(&o1),
        1,
        "exactly the unstamped `mix` division must keep the signed sequence:\n{o1}"
    );
}

/// Build `source` to a fresh exe at `opt`, owned by a [`ScratchExe`] so
/// the artefact leaves the temp dir when the caller drops it.
fn build_at(name: &str, source: &str, source_path: &str, opt: OptLevel) -> ScratchExe {
    let out_dir = env::temp_dir().join("axle_nonneg_param_exec");
    let _ = fs::create_dir_all(&out_dir);
    let nanos = SystemTime::now()
        .duration_since(time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    let sequence = SCRATCH_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let nonce = format!("{nanos}_{sequence}");
    let ext = if cfg!(windows) { ".exe" } else { "" };
    let exe =
        ScratchExe::new(out_dir.join(format!("{name}_{opt:?}_{}_{nonce}{ext}", process::id())));
    let opts = PipelineOptions {
        opt_level: opt,
        ..Default::default()
    };
    compile_to_binary_with_opts(source, source_path, &exe.path().to_string_lossy(), opts)
        .unwrap_or_else(|()| panic!("build {name} at {opt:?} failed"));
    exe
}

/// Every sample must exit 0 at BOTH -O1 and -O3 — value-equivalence of the
/// unsigned lowering (isqrt / ir_probe `pos`), correctness of the retained
/// signed lowering on a negative argument (signed-guard, ir_probe `mix`), and
/// the address-taken exclusion (indirect) all hold at every optimisation level.
#[test]
fn nonneg_param_samples_run_zero_at_o0_and_o3() {
    for name in [
        "nonneg_param_isqrt",
        "nonneg_param_signed_guard",
        "nonneg_param_indirect",
        "nonneg_param_ir_probe",
    ] {
        let path =
            workspace_root().join(format!("tests/samples/compile_pass/optimize/{name}.axle"));
        let source = fs::read_to_string(&path).expect("read sample");
        let source_path = path.to_string_lossy().to_string();
        for opt in [OptLevel::O1, OptLevel::O3] {
            let exe = build_at(name, &source, &source_path, opt);
            let status = match run_under_watchdog(exe.path(), RUN_TIMEOUT) {
                RunOutcome::Exited { code, .. } => code,
                RunOutcome::TimedOut => panic!(
                    "{name} did not terminate within {}s and was killed",
                    RUN_TIMEOUT.as_secs()
                ),
            };
            assert_eq!(
                status,
                Some(0),
                "{name} must exit 0 at {opt:?} (value-equivalence / soundness of the stamp)"
            );
        }
    }
}

/// The seed reaches a parameter **three** calls deep, not one.
///
/// `nonneg_params` computes a seed from the callers' proven intervals, so a
/// parameter can only be proven once its caller's is. One pass therefore reached
/// exactly one hop, and every level below it kept a signed `srem` with its
/// divisor-zero and `INT_MIN / -1` guard blocks — for a divisor bounded to
/// `[0, 50000]` at the top of the chain.
///
/// Read on the **raw** module: the levels are small enough that the `-O1`
/// pipeline inlines the chain and constant-folds the divisor, which hides the
/// very fact under test behind a transformation that has nothing to do with it.
#[test]
fn nonneg_param_seed_crosses_three_call_hops() {
    let ir = emit_ir_raw(
        &workspace_root()
            .join("tests/samples/compile_pass/integers/nonneg_param_through_three_hops.axle"),
        OptLevel::O1,
    )
    .expect("raw IR emit for the three-hop chain");
    let signed = ir.matches(" srem ").count() + ir.matches(" sdiv ").count();
    assert_eq!(
        signed, 0,
        "every level's `%` must lower unsigned once the bound reaches its \
         parameter — {signed} signed division(s) left:\n{ir}"
    );
    assert!(
        !ir.contains("sdiv.guard.panic"),
        "an unsigned lowering carries no divisor-zero / INT_MIN guard:\n{ir}"
    );
}

/// The seed reaches a **method's** parameter, not only a free function's.
///
/// The collector recorded only `Call(Function)` sites and the gate accepted only
/// a `HirFunctionKind::Free` callee, so a method's parameter was never seeded —
/// and a container's own grow helper, where an allocation count or a probe bound
/// lives, is spelled as a method. What licenses the seed is not the callee's
/// shape but that every caller is one the collector saw, which for a method also
/// means no override and no trait slot.
///
/// Read on the **raw** module, for the same reason as the hop chain above: the
/// `-O1` pipeline would inline the two levels and fold the divisor, hiding the
/// fact under a transformation unrelated to it.
#[test]
fn nonneg_param_seed_reaches_a_method_parameter() {
    let ir = emit_ir_raw(
        &workspace_root()
            .join("tests/samples/compile_pass/integers/nonneg_param_into_a_method.axle"),
        OptLevel::O1,
    )
    .expect("raw IR emit for the method-parameter seed");
    let signed = ir.matches(" srem ").count() + ir.matches(" sdiv ").count();
    assert_eq!(
        signed, 0,
        "the method's `%` must lower unsigned once the bound reaches its \
         parameter — {signed} signed division(s) left:\n{ir}"
    );
    assert!(
        ir.contains(" urem "),
        "the assertion above must be non-vacuous: an unsigned remainder has to be \
         present, or the `%` was folded away rather than lowered:\n{ir}"
    );
}

/// A bound survives a **cycle** between a caller's loop and a callee's return.
///
/// `drive` threads `s = mix(s, …)`, so the argument is fed by `mix`'s own return.
/// A `Call` read as ⊤ leaves `s` unbounded from the second iteration on, the join
/// over `mix`'s call sites is never complete, and `mix`'s parameter is seeded at no
/// number of tours — raising the tour cap to 64 changes nothing, which is what
/// makes this a different gap from the hop chain above.
///
/// Three pieces have to line up, and each was checked red on its own: without the
/// summary's consumption at the call site, without the modulus-derived premise
/// candidate, and without the summary's ceiling in the *caller's* widening ladder,
/// this sample keeps its signed `srem` in all three cases.
///
/// Read on the **raw** module, like its siblings: the `-O1` pipeline inlines the
/// two levels and folds the divisor, hiding the fact under a transformation
/// unrelated to it.
#[test]
fn nonneg_return_summary_closes_a_caller_callee_cycle() {
    let ir = emit_ir_raw(
        &workspace_root()
            .join("tests/samples/compile_pass/integers/nonneg_return_through_a_call_cycle.axle"),
        OptLevel::O1,
    )
    .expect("raw IR emit for the call cycle");
    let signed = ir.matches(" srem ").count() + ir.matches(" sdiv ").count();
    assert_eq!(
        signed, 0,
        "the callee's `%` must lower unsigned once its own return bound reaches its \
         parameter through the caller's loop — {signed} signed division(s) left:\n{ir}"
    );
    assert!(
        ir.contains(" urem "),
        "the assertion above must be non-vacuous: an unsigned remainder has to be \
         present, or the `%` was folded away rather than lowered:\n{ir}"
    );
}
