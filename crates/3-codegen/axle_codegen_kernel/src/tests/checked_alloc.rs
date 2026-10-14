//! The return `align` a checked allocation states.
//!
//! `module.verify()` is what rejects `align(0)` and `align(12)`, long after the
//! request that carried them, so these hold the door itself: a refused request
//! emits nothing, an over-large proof states the ceiling, and a representable
//! one prints verbatim.

use crate::annotate::ProvenAlignment;
use crate::bounds::{GuardAbort, SplitLabels};
use crate::calls::{CallArgs, FnParams};
use crate::heap::{emit_checked_alloc, AllocLabels, AllocRequest};
use crate::ir::{Context, IrError, Value};

use super::i64_fn_fixture;

/// Run one request with `align` and report the door's verdict with the module
/// text it left behind. The alignment is claimed at the request — the door that
/// admits an alignment — so a refused one is refused before any instruction
/// exists.
fn allocate_with_align(align: u32) -> (Result<(), IrError>, String) {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(axle_common::IntBits::B64);
    let allocator = module.declare_function(
        "alloc",
        FnParams::new().and(i64t).fn_type(ctx.types().pointer()),
        None,
    );
    let abort =
        module.declare_function("abort_now", FnParams::new().fn_type_void(ctx.types()), None);
    let size = f
        .param(0)
        .and_then(Value::as_int)
        .expect("the fixture takes an i64");
    let args = CallArgs::new().and(size);
    let no_args = CallArgs::new();

    let verdict = ProvenAlignment::claim(align).and_then(|align| {
        emit_checked_alloc(
            &builder.ir(),
            AllocRequest {
                allocator,
                args: &args,
                align,
                dereferenceable: None,
            },
            AllocLabels {
                call: "block",
                compare: "refused",
                split: SplitLabels {
                    abort_block: "alloc.abort",
                    ok_block: "alloc.ok",
                },
                abort_call: "abort",
            },
            GuardAbort {
                panic_fn: abort,
                args: &no_args,
            },
        )
        .map(|_| ())
    });
    (verdict, module.ir_text())
}

/// An alignment LLVM has no encoding for is refused before the call is emitted,
/// so the module never holds the `align(0)` / `align(12)` the verifier aborts on.
#[test]
fn test_a_non_power_of_two_return_align_is_refused_before_the_call() {
    for bad in [0u32, 3, 12, 24] {
        let (verdict, ir) = allocate_with_align(bad);
        assert!(
            matches!(verdict, Err(IrError::Shape { .. })),
            "align {bad} must be refused, got {verdict:?}"
        );
        assert!(
            !ir.contains("call ptr @alloc"),
            "a refused request must emit nothing:\n{ir}"
        );
    }
}

/// A representable alignment prints as asked, and a proof past the ceiling
/// states the ceiling — the cap is on the claim, not a refusal.
#[test]
fn test_a_representable_return_align_prints_and_a_wide_one_is_capped() {
    for (asked, stated) in [(1u32, 1u32), (8, 8), (16, 16), (64, 16), (4096, 16)] {
        let (verdict, ir) = allocate_with_align(asked);
        assert!(
            verdict.is_ok(),
            "align {asked} must be accepted: {verdict:?}"
        );
        assert!(
            ir.contains(&format!("align {stated} ptr @alloc")),
            "align {asked} must state {stated}:\n{ir}"
        );
    }
}
