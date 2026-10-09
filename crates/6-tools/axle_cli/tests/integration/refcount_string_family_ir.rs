//! The refcount and string families as codegen emits them — the memory
//! orderings a shared handle moves under, and which concat entry a flat
//! interpolation reaches.
//!
//! Both decisions are correct on every single-threaded run and on every input a
//! sample can carry. A shared strong count moved under a weaker ordering than
//! its runtime counterpart still increments and decrements to the right value;
//! the difference is a data race the compiler promised not to have, visible
//! only when two threads actually race the same handle, on a machine that
//! reorders. A wide interpolation lowered through the left-folded binary chain
//! instead of the variadic join computes the identical string; the difference
//! is the O(N²) prefix recopy. Neither changes an answer, so the guard reads the
//! emitted IR.
//!
//! Read with [`emit_ir_raw`](super::support::emit_ir_raw): the property is what
//! codegen produced, not what survives the optimiser's own inlining of the
//! concat shim.

use axle_codegen::OptLevel;
use axle_common::abi::{fn_name, mod_path, stdlib_symbol, symbol};

use super::support::{call_needle, function_body, raw_ir_at};

/// A `Shared<Node>` chain whose handle is handed to a `spawn`, so
/// `thread_locality` keeps `Node`'s strong count on the atomic path.
const SPAWN_ESCAPES: &str =
    "tests/samples/compile_pass/optimize/shared_rc_thread_local_spawn_escapes.axle";

/// Three flat interpolations, each of seven parts — every one at or above the
/// variadic threshold.
const WIDE_INTERPOLATION: &str = "tests/samples/compile_pass/strings/concat_variadic_wide.axle";

/// A two-part concat (`"answer: " + n`), below the variadic threshold.
const NARROW_CONCAT: &str = "tests/samples/compile_pass/strings/concat_with_primitives.axle";

/// The binary `a + b` concat shim, as the stdlib-build mangling produces it —
/// resolved from the same table codegen resolves it from rather than spelled,
/// so a rename lands here mechanically instead of turning the guard into a
/// search for a symbol no one defines.
fn binary_concat_symbol() -> String {
    stdlib_symbol::mangle(mod_path::TEXT, fn_name::STRING_CONCAT_INTERNAL)
}

/// The (op, ordering) of every inline atomic that consumes a **strong-count**
/// GEP — the `i64 -16` byte offset of the `Shared<T>` header.
///
/// Scoped to that GEP rather than counted module-wide: the header's other
/// fields and any carried stdlib body's own atomics are not the fact under
/// test, and a bare `atomicrmw` count would read them as one. The GEP's result
/// feeds the `atomicrmw` in codegen's emission, so an adjacent-line scan finds
/// it — the same association the thread-locality guard beside this file uses.
fn strong_count_atomics(ir: &str) -> Vec<(String, String)> {
    const ORDERINGS: [&str; 5] = ["monotonic", "release", "acquire", "acq_rel", "seq_cst"];
    let lines: Vec<&str> = ir.lines().collect();
    let mut out = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        if !(line.contains("getelementptr") && line.contains("i64 -16")) {
            continue;
        }
        for cand in lines.iter().skip(i + 1).take(3) {
            let Some(after) = cand.trim().split_once(" = ").map(|(_, rhs)| rhs) else {
                continue;
            };
            let Some(rest) = after.strip_prefix("atomicrmw ") else {
                continue;
            };
            let op = rest
                .split_whitespace()
                .next()
                .unwrap_or_default()
                .to_string();
            let ordering = ORDERINGS
                .iter()
                .find(|o| cand.contains(**o))
                .map(|o| o.to_string())
                .unwrap_or_default();
            out.push((op, ordering));
            break;
        }
    }
    out
}

/// The atomic strong count is bumped `monotonic` and dropped `release`, with an
/// `Acquire` fence on the last drop — the runtime's `Relaxed` / `Release` /
/// `Acquire` discipline, transcribed inline.
///
/// The orderings are the whole reason the increment is not `seq_cst`: the caller
/// already holds a live reference, so the bump publishes nothing, and the
/// cross-thread happens-before is carried entirely by the decrement's `Release`
/// plus the last-drop `Acquire` fence. A `seq_cst` increment still counts
/// correctly and costs a needless barrier; a `Relaxed` decrement still
/// decrements and lets the destructor read a stale payload.
///
/// Reddens if the strong-count increment emits any ordering but `Relaxed`
/// (spelled `monotonic`), if the decrement emits any but `Release`, or if the
/// last-drop `fence` is dropped to `Relaxed` — three separate edits, each
/// invisible in a program's answer.
#[test]
fn test_atomic_strong_count_is_monotonic_inc_release_dec_with_an_acquire_fence() {
    let ir = raw_ir_at(SPAWN_ESCAPES, OptLevel::O1);
    let atomics = strong_count_atomics(&ir);

    assert!(
        atomics.iter().any(|(op, _)| op == "add"),
        "the sample must bump the strong count, or the assertions below measure \
         nothing:\n{ir}"
    );
    assert!(
        atomics.iter().any(|(op, _)| op == "sub"),
        "the sample must drop the strong count:\n{ir}"
    );
    for (op, ordering) in &atomics {
        let expected = match op.as_str() {
            "add" => "monotonic",
            "sub" => "release",
            other => panic!("unexpected atomic op `{other}` on the strong count:\n{ir}"),
        };
        assert_eq!(
            ordering, expected,
            "a strong-count `{op}` must be `{expected}`, got `{ordering}` — the \
             inline ordering diverged from the runtime it transcribes:\n{ir}"
        );
    }
    assert!(
        ir.lines()
            .any(|l| l.contains("fence") && l.contains("acquire")),
        "the last-drop edge must carry an `Acquire` fence, or the destructor can \
         read a payload another thread's `Release` has published but this one \
         has not observed:\n{ir}"
    );
}

/// A flat interpolation at or above the variadic threshold joins in one
/// `axle_string_concat_n(parts, count)` call, not the left-folded binary chain.
///
/// The two compute the same string; the difference is the O(N) single pass
/// versus recopying the growing prefix at every `+`. The variadic path only
/// fires because `materialize_temps` left the interpolation **flat** — a
/// `+`-chain reaches codegen already split into two-part temps, so this is a
/// property of the flat node codegen actually received, which no hand-built HIR
/// reproduces.
///
/// Reddens if `string_concat` stops routing `>= STRING_CONCAT_VARIADIC_MIN_PARTS`
/// parts to `concat_variadic`, which would put the binary shim in `main` in its
/// place.
#[test]
fn test_wide_flat_interpolation_joins_variadically_not_binary() {
    let ir = raw_ir_at(WIDE_INTERPOLATION, OptLevel::O1);
    let main = function_body(&ir, "main");
    let binary = binary_concat_symbol();

    assert!(
        main.contains(&call_needle(symbol::STRING_CONCAT_N)),
        "a wide flat interpolation must reach `{}` — one allocation, each part \
         copied once:\n{main}",
        symbol::STRING_CONCAT_N
    );
    assert!(
        !main.contains(&call_needle(&binary)),
        "the variadic path must not fall back to the binary `{binary}` — the \
         left-folded chain recopies the growing prefix at every part:\n{main}"
    );
}

/// A two-part concat stays on the binary shim, never the variadic join.
///
/// This is the control on the threshold: if it moved, `a + b` would take the
/// parts-array materialisation the variadic path needs — an alloca and a loop
/// of stores — for a join the binary shim does in one call. It computes the
/// same string either way, so only the emitted call says which shape was taken.
///
/// Reddens if the variadic branch's `parts.len() >= STRING_CONCAT_VARIADIC_MIN_PARTS`
/// gate drops to `>= 2`, sending the common two-part concat down the join path.
#[test]
fn test_two_part_concat_takes_the_binary_shim_not_the_variadic_join() {
    let ir = raw_ir_at(NARROW_CONCAT, OptLevel::O1);
    let main = function_body(&ir, "main");
    let binary = binary_concat_symbol();

    assert!(
        main.contains(&call_needle(&binary)),
        "a two-part concat must reach the binary `{binary}` — the variadic join \
         is a single allocation for a wide shape, not for `a + b`:\n{main}"
    );
    assert!(
        !main.contains(&call_needle(symbol::STRING_CONCAT_N)),
        "a two-part concat must not materialise the variadic parts array for \
         `{}`:\n{main}",
        symbol::STRING_CONCAT_N
    );
}
