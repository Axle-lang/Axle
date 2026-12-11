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

use crate::tests::i64_fn_fixture;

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

/// What the allocator the request calls is declared to return.
#[derive(Clone, Copy)]
enum AllocatorReturn {
    Pointer,
    Integer,
    Nothing,
}

/// Run one checked allocation against an allocator declared to return `returns`, with
/// the given size claim, and report the verdict with the module text it left behind.
fn allocate_returning(
    returns: AllocatorReturn,
    dereferenceable: Option<u64>,
) -> (Result<(), IrError>, String) {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(axle_common::IntBits::B64);
    let signature = match returns {
        AllocatorReturn::Pointer => FnParams::new().and(i64t).fn_type(ctx.types().pointer()),
        AllocatorReturn::Integer => FnParams::new().and(i64t).fn_type(i64t),
        AllocatorReturn::Nothing => FnParams::new().and(i64t).fn_type_void(ctx.types()),
    };
    let allocator = module.declare_function("alloc", signature, None);
    let abort =
        module.declare_function("abort_now", FnParams::new().fn_type_void(ctx.types()), None);
    let size = f
        .param(0)
        .and_then(Value::as_int)
        .expect("the fixture takes an i64");
    let args = CallArgs::new().and(size);
    let no_args = CallArgs::new();
    let align = ProvenAlignment::claim(8).expect("8 is representable");

    let verdict = emit_checked_alloc(
        &builder.ir(),
        AllocRequest {
            allocator,
            args: &args,
            align,
            dereferenceable,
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
    .map(|_| ());
    (verdict, module.ir_text())
}

/// A constant size states `dereferenceable_or_null` on the return: the allocator's
/// result addresses that many bytes or is null, and the claim says exactly that.
#[test]
fn test_checked_alloc_states_dereferenceable_or_null_for_a_constant_size() {
    let (verdict, ir) = allocate_returning(AllocatorReturn::Pointer, Some(16));

    assert!(verdict.is_ok(), "the request must be accepted: {verdict:?}");
    assert!(
        ir.contains("dereferenceable_or_null(16) ptr @alloc"),
        "the return must carry the size claim:\n{ir}"
    );
}

/// A dynamic size states nothing about the return: the claim is only made for a size
/// the compiler knows.
#[test]
fn test_checked_alloc_states_no_dereferenceable_for_a_dynamic_size() {
    let (verdict, ir) = allocate_returning(AllocatorReturn::Pointer, None);

    assert!(verdict.is_ok(), "the request must be accepted: {verdict:?}");
    assert!(
        !ir.contains("dereferenceable"),
        "no size claim may be stated for a dynamic size:\n{ir}"
    );
}

/// The null path calls the abort and ends in `unreachable`, and the guard that selects
/// it compares the returned pointer with null: all three are what keep the stores
/// after the allocation off the refusal path.
#[test]
fn test_checked_alloc_branches_on_null_into_an_abort_that_ends_unreachable() {
    let (verdict, ir) = allocate_returning(AllocatorReturn::Pointer, None);

    assert!(verdict.is_ok(), "the request must be accepted: {verdict:?}");
    assert!(
        ir.contains("icmp eq ptr"),
        "the returned pointer must be compared with null:\n{ir}"
    );
    assert!(
        ir.contains("call void @abort_now()"),
        "the null path must call the abort:\n{ir}"
    );
    assert!(
        ir.contains("unreachable"),
        "the null path must end in unreachable:\n{ir}"
    );
}

/// An allocator that returns no value cannot yield a pointer, so the call site is
/// refused with the invariant named, rather than a null path built over nothing.
#[test]
fn test_checked_alloc_refuses_an_allocator_that_returns_no_value() {
    let (verdict, _ir) = allocate_returning(AllocatorReturn::Nothing, None);

    assert!(
        matches!(
            verdict,
            Err(IrError::Shape {
                invariant: "allocator call returned no value",
                ..
            })
        ),
        "a void allocator must be refused, got {verdict:?}"
    );
}

/// An allocator declared to return an integer does not return a pointer, so the
/// refusal names the pointer invariant instead of storing through the value.
#[test]
fn test_checked_alloc_refuses_an_allocator_that_returns_an_integer() {
    let (verdict, _ir) = allocate_returning(AllocatorReturn::Integer, None);

    assert!(
        matches!(
            verdict,
            Err(IrError::Shape {
                invariant: "an allocator returns a pointer",
                ..
            })
        ),
        "an integer-returning allocator must be refused, got {verdict:?}"
    );
}
