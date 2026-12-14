//! IR-shape guard for the `@float(fast)`-gated float accumulator reduction.
//!
//! `hir_passes::auto_vectorize::leave` rewrites a float `acc = acc +
//! arr[i]` loop into a vector accumulator plus a horizontal fold only
//! when the enclosing function carries `FpMode::Fast` — reassociating a
//! float sum is unsound under the default `FpMode::Contract` or under
//! `FpMode::Strict`. This is a sema-level rewrite (unaffected by the
//! codegen `OptLevel`), so both samples are checked at `-O3` purely to
//! mirror this crate's other IR-shape guards (`native_ir_inline.rs`).
//!
//! A regression here — the `@float(fast)` gate silently dropped, or the
//! reassociation applied without the annotation — is invisible to the
//! plain compile+run samples (`fast_float_reduction.axle` /
//! `_control.axle`) whenever the chosen operands stay bit-exact under
//! reassociation; the IR text is the only place the vectorized shape
//! itself is observable.

use axle_codegen::OptLevel;

use super::support::{emit_ir, workspace_root};

const FAST_SAMPLE: &str = "tests/samples/compile_pass/simd/fast_float_reduction.axle";
const CONTROL_SAMPLE: &str = "tests/samples/compile_pass/simd/fast_float_reduction_control.axle";

/// `true` when the IR shows a vectorized float horizontal-add reduction.
///
/// Codegen emits the fixed halving tree, whose witness is a `shufflevector`
/// taking fewer lanes than its source (a half of the bundle). Under the
/// `fast` flags the tree carries, LLVM may re-form the chain into an
/// `llvm.vector.reduce.fadd`, which that mode allows, so the intrinsic counts
/// too.
fn has_vector_fadd_reduce(ir: &str) -> bool {
    ir.contains("llvm.vector.reduce.fadd") || ir.lines().any(takes_a_half)
}

/// `true` when `line` is a `shufflevector` whose result has fewer lanes than
/// the vector it reads: `shufflevector <4 x double> %v, …, <2 x i32> …`.
fn takes_a_half(line: &str) -> bool {
    let Some((_, operands)) = line.split_once("shufflevector <") else {
        return false;
    };
    let source = operands
        .split(' ')
        .next()
        .and_then(|n| n.parse::<u32>().ok());
    let picked = operands
        .rsplit_once(" x i32> <")
        .and_then(|(head, _)| head.rsplit('<').next())
        .and_then(|n| n.parse::<u32>().ok());
    matches!((source, picked), (Some(from), Some(to)) if to < from)
}

/// `true` when the IR carries a fast-math-flagged vector float add, in
/// either spelling the reassociated reduction can take:
///
/// - `fadd fast <N x double>` — the per-lane accumulate of a vectorized
///   main loop;
/// - a `fast`-flagged `llvm.vector.reduce.fadd` **call** — the horizontal
///   fold at the loop exit, whose fast-math flag is precisely what makes
///   its reassociation legal.
///
/// Both witness the one property the guard exists to lock: the float
/// reduction was reassociated under fast-math. The per-lane accumulate is
/// not independently observable — over a constant array LLVM folds the
/// vector `fadd`s into the fold's operands, leaving the flagged reduce as
/// the sole survivor — so pinning the loop-body spelling alone tracks a
/// backend version rather than the property.
///
/// The `call` requirement keeps the bare `declare` of the intrinsic (which
/// carries no fast-math flag) from matching.
fn has_fast_vector_fadd(ir: &str) -> bool {
    ir.lines().any(|l| {
        l.contains("fadd fast <") || l.contains("fadd reassoc") || is_fast_vector_reduce_call(l)
    })
}

/// `true` when `line` is a *call* to the horizontal float-add reduce
/// intrinsic carrying a reassociation-permitting fast-math flag.
fn is_fast_vector_reduce_call(line: &str) -> bool {
    line.contains("call")
        && line.contains("llvm.vector.reduce.fadd")
        && (line.contains("fast") || line.contains("reassoc"))
}

/// `true` when the IR carries a *scalar* float add — a `fadd` on a
/// non-vector operand (`fadd double`/`fadd float`, no `<N x …>`).
///
/// This is the non-vacuity witness for the control sample. The control's
/// array must be seeded so the summed floats are mutually independent
/// (`fast_float_reduction_control.axle` uses a non-affine `arr[i] = i +
/// base*arr[i-1]` recurrence over an opaque `base`): an affine seed like
/// `arr[i] = i + base` has the closed form `136 + 17·base`, which LLVM 21
/// folds away entirely at -O3, leaving *no* `fadd` at all — the
/// "stays scalar" assertions would then hold on a body that computes
/// nothing. Requiring a surviving scalar `fadd` keeps a future revert to a
/// foldable seed from silently re-hollowing the control.
fn has_scalar_fadd(ir: &str) -> bool {
    ir.lines()
        .any(|l| l.contains("fadd") && !l.contains('<') && !l.contains("declare"))
}

/// The `@float(fast)` sample must vectorize: a fast-math vector float add
/// (per-lane accumulate or flagged horizontal fold), plus the horizontal
/// reduce (the tree, or the intrinsic LLVM re-formed it into) that folds the
/// lanes back to a scalar.
#[test]
fn fast_float_reduction_vectorizes_with_fast_math() {
    let sample = workspace_root().join(FAST_SAMPLE);
    let ir = emit_ir(&sample, OptLevel::O3).expect("O3 emit");
    assert!(
        has_fast_vector_fadd(&ir),
        "expected a fast-math vector float add in the @float(fast) sample — either a \
         vector `fadd fast` accumulate or a `fast`-flagged \
         llvm.vector.reduce.fadd fold; got IR:\n{ir}"
    );
    assert!(
        has_vector_fadd_reduce(&ir),
        "expected a vectorized float horizontal-add reduction (the halving \
         tree's half-taking shufflevector, or llvm.vector.reduce.fadd) in the \
         @float(fast) sample; got IR:\n{ir}"
    );
}

/// The control sample (same loop, no `@float(fast)`) must stay entirely scalar:
/// no vector-typed `fadd` anywhere, and no horizontal reduce call/intrinsic.
#[test]
fn fast_float_reduction_control_stays_scalar() {
    let sample = workspace_root().join(CONTROL_SAMPLE);
    let ir = emit_ir(&sample, OptLevel::O3).expect("O3 emit");
    assert!(
        !has_fast_vector_fadd(&ir),
        "the non-@float(fast) control must carry no fast-math vector float add in \
         any spelling (reassociation is unsound under FpMode::Contract); \
         got IR:\n{ir}"
    );
    assert!(
        !has_vector_fadd_reduce(&ir),
        "the non-@float(fast) control must carry no horizontal float-add \
         reduction (tree or intrinsic); got IR:\n{ir}"
    );
    // Non-vacuity: the control must still *compute* a float sum at -O3.
    // A foldable seed would erase every `fadd`, making the two negative
    // assertions above hold on an empty body (the vacuity this sample was
    // redesigned to defeat).
    assert!(
        has_scalar_fadd(&ir),
        "the control's float reduction folded away at -O3 — no scalar `fadd` \
         survives, so the scalar-only assertions are vacuous. The array seed \
         must keep the summed elements mutually independent (non-affine \
         recurrence over an opaque source); got IR:\n{ir}"
    );
}
