//! IR-shape guard for the `@fast`-gated float accumulator reduction.
//!
//! `hir_passes::auto_vectorize::reduce` rewrites a float `acc = acc +
//! arr[i]` loop into a vector accumulator plus a horizontal fold only
//! when the enclosing function carries `FpMode::Fast` — reassociating a
//! float sum is unsound under the default `FpMode::Contract` or under
//! `FpMode::Strict`. This is a sema-level rewrite (unaffected by the
//! codegen `OptLevel`), so both samples are checked at `-O3` purely to
//! mirror this crate's other IR-shape guards (`native_ir_inline.rs`).
//!
//! A regression here — the `@fast` gate silently dropped, or the
//! reassociation applied without the annotation — is invisible to the
//! plain compile+run samples (`fast_float_reduction.axle` /
//! `_control.axle`) whenever the chosen operands stay bit-exact under
//! reassociation; the IR text is the only place the vectorized shape
//! itself is observable.

use super::support::{emit_ir, workspace_root};
use axle_codegen::OptLevel;

const FAST_SAMPLE: &str = "tests/samples/compile_pass/simd/fast_float_reduction.axle";
const CONTROL_SAMPLE: &str = "tests/samples/compile_pass/simd/fast_float_reduction_control.axle";

/// `true` when the IR shows a vectorized float horizontal-add reduction:
/// either the inline `llvm.vector.reduce.fadd.*` intrinsic (a lane width
/// with no registered runtime kernel) or the `__axle_simd_reduce_fadd_*`
/// runtime-kernel trampoline (`f32x4`/`f32x8`/`f64x2`/`f64x4`, see
/// `axle_common::limits::SIMD_DISPATCH_SHAPES`) — codegen picks between
/// the two per shape, so the guard must recognise both.
fn has_vector_fadd_reduce(ir: &str) -> bool {
    ir.contains("llvm.vector.reduce.fadd") || ir.contains("__axle_simd_reduce_fadd_")
}

/// `true` when the IR shows a fast-math-flagged, vector-typed `fadd` —
/// the per-lane accumulate the vectorized main loop emits. Distinct from
/// [`has_vector_fadd_reduce`] (the horizontal fold at the loop exit): this
/// one pins the *main loop body*, so the guard still fails if only the
/// final fold vectorized but the loop itself didn't.
fn has_fast_vector_fadd(ir: &str) -> bool {
    ir.lines()
        .any(|l| l.contains("fadd fast <") || l.contains("fadd reassoc"))
}

/// The `@fast` sample must vectorize: a fast-math vector `fadd` in the
/// main loop, plus the horizontal reduce (intrinsic or trampoline) that
/// folds the lanes back into a scalar.
#[test]
fn fast_float_reduction_vectorizes_with_fast_math() {
    let sample = workspace_root().join(FAST_SAMPLE);
    let ir = emit_ir(&sample, OptLevel::O3).expect("O3 emit");
    assert!(
        has_fast_vector_fadd(&ir),
        "expected a fast-math vector `fadd` in the @fast sample's main loop; \
         got IR:\n{ir}"
    );
    assert!(
        has_vector_fadd_reduce(&ir),
        "expected a vectorized float horizontal-add reduction (inline \
         llvm.vector.reduce.fadd or the __axle_simd_reduce_fadd_* runtime \
         kernel) in the @fast sample; got IR:\n{ir}"
    );
}

/// The control sample (same loop, no `@fast`) must stay entirely scalar:
/// no vector-typed `fadd` anywhere, and no horizontal reduce call/intrinsic.
#[test]
fn fast_float_reduction_control_stays_scalar() {
    let sample = workspace_root().join(CONTROL_SAMPLE);
    let ir = emit_ir(&sample, OptLevel::O3).expect("O3 emit");
    assert!(
        !has_fast_vector_fadd(&ir),
        "the non-@fast control must not vectorize the float reduction \
         (reassociation is unsound under FpMode::Contract); got IR:\n{ir}"
    );
    assert!(
        !has_vector_fadd_reduce(&ir),
        "the non-@fast control must carry no horizontal float-add \
         reduction (intrinsic or runtime kernel); got IR:\n{ir}"
    );
}
