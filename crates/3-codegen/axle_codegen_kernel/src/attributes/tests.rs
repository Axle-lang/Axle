//! The standing proof that every spelling still resolves: each attribute is
//! attached and read back out of the printed IR.

use axle_common::IntBits;

use super::align::MAX_ALIGN;
use super::alloc_kind::*;
use super::call_site::*;
use super::declare::*;
use super::effects::*;
use super::kind::*;
use crate::calls::{CallArgs, FnParams};
use crate::ir::{Context, Function, IrError, Value};
use crate::module::Module;

/// A `void(ptr, ptr)` function so param-position attributes are legal.
fn two_ptr_fn<'ctx>(ctx: &'ctx Context, module: &Module<'ctx>, name: &str) -> Function<'ctx> {
    let ptr = ctx.types().pointer();
    let ty = FnParams::new().and(ptr).and(ptr).fn_type_void(ctx.types());
    module.declare_function(name, ty, None)
}

#[test]
fn test_apply_fn_attr_nounwind_appears_in_ir() {
    let context = Context::new();
    let module = context.open_module("t");
    let f = two_ptr_fn(&context, &module, "f");
    apply_fn_attr(context.types(), f, AttrKind::Nounwind);
    apply_fn_attr(context.types(), f, AttrKind::Cold);
    let ir = module.ir_text();
    assert!(
        ir.contains("nounwind"),
        "nounwind must be attached; got:\n{ir}"
    );
    assert!(ir.contains("cold"), "cold must be attached; got:\n{ir}");
    module.verify().expect("module must verify");
}

#[test]
fn test_apply_fn_string_appears_in_ir() {
    let context = Context::new();
    let module = context.open_module("t");
    let f = two_ptr_fn(&context, &module, "f");
    apply_fn_string(context.types(), f, "frame-pointer", "all");
    let ir = module.ir_text();
    assert!(
        ir.contains("\"frame-pointer\"=\"all\""),
        "string attribute must round-trip; got:\n{ir}"
    );
    module.verify().expect("module must verify");
}

#[test]
fn test_memory_effect_pack_readonly_matches_expected_bits() {
    // ReadOnly everywhere: Read (=1) in all FOUR 2-bit slots →
    // 1 | (1<<2) | (1<<4) | (1<<6) = 1 | 4 | 16 | 64 = 85 (LLVM's
    // `memory(read)`). `other` (globals) at bit 6 must be set.
    let spec = MemoryEffectSpec {
        argmem: Access::Read,
        inaccessible: Access::Read,
        errno: Access::Read,
        other: Access::Read,
    };
    assert_eq!(spec.pack(), 85);
    // ArgMem-write only: Write (=2) in argmem, NoAccess elsewhere → 2.
    let arg_write = MemoryEffectSpec {
        argmem: Access::Write,
        inaccessible: Access::None,
        errno: Access::None,
        other: Access::None,
    };
    assert_eq!(arg_write.pack(), 2);
    // `other` (globals) sits at bit 6, NOT bit 4 (errnomem): an
    // other-only Read is 64, distinct from an errno-only Read (16).
    let other_only = MemoryEffectSpec {
        argmem: Access::None,
        inaccessible: Access::None,
        errno: Access::None,
        other: Access::Read,
    };
    assert_eq!(other_only.pack(), 64);
    let errno_only = MemoryEffectSpec {
        argmem: Access::None,
        inaccessible: Access::None,
        errno: Access::Read,
        other: Access::None,
    };
    assert_eq!(errno_only.pack(), 16);
}

#[test]
fn test_apply_fn_memory_effect_attaches_memory_attribute() {
    let context = Context::new();
    let module = context.open_module("t");
    let f = two_ptr_fn(&context, &module, "f");
    apply_fn_memory_effect(
        context.types(),
        f,
        MemoryEffectSpec {
            argmem: Access::Read,
            inaccessible: Access::None,
            errno: Access::None,
            other: Access::None,
        },
    );
    let ir = module.ir_text();
    assert!(
        ir.contains("memory("),
        "memory(…) must be attached; got:\n{ir}"
    );
    module.verify().expect("module must verify");
}

#[test]
fn test_apply_param_attr_lands_at_requested_index() {
    let context = Context::new();
    let module = context.open_module("t");
    let f = two_ptr_fn(&context, &module, "f");
    // A body makes `f` a definition, so its params print as `%0` / `%1`
    // (a bare declaration prints `declare void @f(ptr, ptr nonnull)` with no
    // value names, and the index assertion could not observe placement).
    let builder = context.open_builder();
    let ir = builder.ir();
    ir.position(ir.append_in(f, "entry"));
    ir.ret(None).expect("ret void");
    // Stamp nonnull on the SECOND parameter only.
    apply_param_attr(context.types(), f, AttrKind::Nonnull, 1);
    let ir = module.ir_text();
    assert!(
        ir.contains("nonnull %1"),
        "nonnull must land on param 1; got:\n{ir}"
    );
    assert!(
        !ir.contains("nonnull %0"),
        "param 0 must carry no nonnull; got:\n{ir}"
    );
    module.verify().expect("module must verify");
}

#[test]
fn test_apply_return_attr_appears_on_return_slot() {
    let context = Context::new();
    let module = context.open_module("t");
    let ptr = context.types().pointer();
    let f = module.declare_function("g", FnParams::new().fn_type(ptr), None);
    apply_return_attr(context.types(), f, AttrKind::Noalias);
    let ir = module.ir_text();
    assert!(
        ir.contains("noalias"),
        "return noalias must attach; got:\n{ir}"
    );
    module.verify().expect("module must verify");
}

#[test]
fn test_set_call_conv_sets_fastcc() {
    // LLVM `fastcc` numeric id is 8.
    const FASTCC: u32 = 8;
    let context = Context::new();
    let module = context.open_module("t");
    let f = two_ptr_fn(&context, &module, "f");
    set_call_conv(f, FASTCC);
    assert_eq!(f.call_convention(), FASTCC);
    let ir = module.ir_text();
    assert!(ir.contains("fastcc"), "fastcc must appear; got:\n{ir}");
}

/// A `void(ptr)` DEFINITION (one param, a body) so param-position
/// attributes print against a named `%0`.
fn defined_one_ptr_fn<'ctx>(
    ctx: &'ctx Context,
    module: &Module<'ctx>,
    name: &str,
) -> Function<'ctx> {
    let signature = FnParams::new()
        .and(ctx.types().pointer())
        .fn_type_void(ctx.types());
    let f = module.declare_function(name, signature, None);
    let builder = ctx.open_builder();
    let ir = builder.ir();
    ir.position(ir.append_in(f, "entry"));
    ir.ret(None).expect("ret void");
    f
}

/// EVERY function-position [`AttrKind`] resolves to a non-zero LLVM kind id
/// and round-trips into the printed IR. This is the standing proof the
/// module docstring promises: a spelling that failed to resolve would
/// attach `create_enum_attribute(0, …)` — nothing — and its text would be
/// absent here. Each attr lands on its OWN function so no illegal
/// combination (e.g. `noreturn` + `willreturn`) is ever formed.
#[test]
fn test_every_function_position_attr_kind_round_trips_in_ir() {
    let cases = [
        (AttrKind::Nounwind, "nounwind"),
        (AttrKind::Noreturn, "noreturn"),
        (AttrKind::Nofree, "nofree"),
        (AttrKind::Nosync, "nosync"),
        (AttrKind::Willreturn, "willreturn"),
        (AttrKind::Mustprogress, "mustprogress"),
        (AttrKind::Inlinehint, "inlinehint"),
        (AttrKind::Alwaysinline, "alwaysinline"),
        (AttrKind::Cold, "cold"),
        (AttrKind::Uwtable, "uwtable"),
    ];
    let context = Context::new();
    let module = context.open_module("t");
    for (i, (kind, spelling)) in cases.iter().enumerate() {
        let f = two_ptr_fn(&context, &module, &format!("fn_attr_{i}"));
        apply_fn_attr(context.types(), f, *kind);
        let ir = f.text();
        assert!(
            ir.contains(spelling),
            "{spelling} must resolve and attach; got:\n{ir}"
        );
    }
}

/// EVERY parameter-position [`AttrKind`] resolves and round-trips on a
/// pointer parameter — including `CapturesNone`, whose LLVM 21 spelling is
/// `captures(none)` (the retired standalone `nocapture`). Each on its own
/// function so `readonly` + `writeonly` never collide on one param.
#[test]
fn test_every_param_position_attr_kind_round_trips_in_ir() {
    let cases = [
        (AttrKind::Nonnull, "nonnull"),
        (AttrKind::Noundef, "noundef"),
        (AttrKind::Noalias, "noalias"),
        (AttrKind::ReadonlyParam, "readonly"),
        (AttrKind::WriteonlyParam, "writeonly"),
        (AttrKind::CapturesNone, "captures(none)"),
    ];
    let context = Context::new();
    let module = context.open_module("t");
    for (i, (kind, spelling)) in cases.iter().enumerate() {
        let f = defined_one_ptr_fn(&context, &module, &format!("param_attr_{i}"));
        apply_param_attr(context.types(), f, *kind, 0);
        let ir = f.text();
        assert!(
            ir.contains(spelling),
            "{spelling} must resolve and attach on the param; got:\n{ir}"
        );
    }
}

/// `allockind` is attached as LLVM's integer-valued enum attribute, printed
/// `allockind("...")` — never the inert string form `"allockind"="..."`.
///
/// The expected spelling is the **literal**, not `kind.spelling()`: deriving
/// the expectation from the kind compares one set of bits to itself and passes
/// on a mask that lost a flag.
#[test]
fn test_apply_fn_alloc_kind_prints_the_enum_form() {
    let sets = [
        (
            AllocFnKind::FRESH_UNINITIALIZED,
            "allockind(\"alloc,uninitialized\")",
        ),
        (AllocFnKind::FRESH_ZEROED, "allockind(\"alloc,zeroed\")"),
    ];
    let context = Context::new();
    let module = context.open_module("t");
    let ptr = context.types().pointer();
    for (i, (kind, want)) in sets.into_iter().enumerate() {
        let f = module.declare_function(&format!("k{i}"), FnParams::new().fn_type(ptr), None);
        apply_fn_alloc_kind(context.types(), f, kind);
        let ir = f.text();
        assert!(ir.contains(want), "want {want}; got:\n{ir}");
        assert!(
            !ir.contains("\"allockind\"="),
            "the string spelling is inert; got:\n{ir}"
        );
    }
    module.verify().expect("module must verify");
}

/// The constants and the print table are one fact: each constant's
/// `spelling()` reads the words its bits select out of `ALLOC_FLAG_WORDS`, so a
/// mask that lost a flag, or a table row whose bit moved, fails here.
#[test]
fn test_alloc_fn_kind_constants_spell_their_declared_words() {
    assert_eq!(
        AllocFnKind::FRESH_UNINITIALIZED.spelling(),
        "alloc,uninitialized"
    );
    assert_eq!(AllocFnKind::FRESH_ZEROED.spelling(), "alloc,zeroed");
}

/// `allocsize(elt)` — the single-argument `malloc` shape: `num_elts` packs
/// to `0xFFFFFFFF` ("no count arg"), so only the element index prints.
#[test]
fn test_apply_fn_allocsize_malloc_shape_prints_single_index() {
    let context = Context::new();
    let module = context.open_module("t");
    let ptr = context.types().pointer();
    let i64_ty = context.types().int(IntBits::B64);
    let f = module.declare_function("m", FnParams::new().and(i64_ty).fn_type(ptr), None);
    apply_fn_allocsize(context.types(), f, 0, None);
    let ir = module.ir_text();
    assert!(
        ir.contains("allocsize(0)"),
        "malloc-shape allocsize prints one index; got:\n{ir}"
    );
    assert!(
        !ir.contains("allocsize(0, "),
        "no phantom second index; got:\n{ir}"
    );
}

/// `allocsize(elt, num)` — the two-argument `calloc` shape (`total =
/// arg[num] * arg[elt]`). Locks the operand packing `(elt << 32) | num`
/// by reading the printed indices back.
#[test]
fn test_apply_fn_allocsize_calloc_shape_prints_two_indices() {
    let context = Context::new();
    let module = context.open_module("t");
    let ptr = context.types().pointer();
    let i64_ty = context.types().int(IntBits::B64);
    let f = module.declare_function(
        "c",
        FnParams::new().and(i64_ty).and(i64_ty).fn_type(ptr),
        None,
    );
    apply_fn_allocsize(context.types(), f, 1, Some(0));
    let ir = module.ir_text();
    assert!(
        ir.contains("allocsize(1,0)"),
        "calloc-shape allocsize prints (elt, num); got:\n{ir}"
    );
}

/// An arbitrary index pair round-trips exactly — a further guard that the
/// `(elt << 32) | num` packing is not accidentally swapped or truncated.
#[test]
fn test_apply_fn_allocsize_arbitrary_indices_round_trip() {
    let context = Context::new();
    let module = context.open_module("t");
    let ptr = context.types().pointer();
    let i64_ty = context.types().int(IntBits::B64);
    let six = (0..6).fold(FnParams::new(), |p, _| p.and(i64_ty));
    let f = module.declare_function("a", six.fn_type(ptr), None);
    apply_fn_allocsize(context.types(), f, 3, Some(5));
    let ir = module.ir_text();
    assert!(
        ir.contains("allocsize(3,5)"),
        "indices must round-trip as (3, 5); got:\n{ir}"
    );
}

/// `dereferenceable(n)` attaches on the requested parameter with its exact
/// byte count.
#[test]
fn test_apply_param_dereferenceable_prints_exact_byte_count() {
    let context = Context::new();
    let module = context.open_module("t");
    let f = defined_one_ptr_fn(&context, &module, "d");
    apply_param_dereferenceable(context.types(), f, 16, 0);
    let ir = module.ir_text();
    assert!(
        ir.contains("dereferenceable(16)"),
        "dereferenceable(16) must attach; got:\n{ir}"
    );
}

/// `align(n)` attaches on the requested parameter with its exact alignment.
#[test]
fn test_apply_param_align_prints_exact_alignment() {
    let context = Context::new();
    let module = context.open_module("t");
    let f = defined_one_ptr_fn(&context, &module, "al");
    apply_param_align(context.types(), f, 16, 0).expect("16 is a valid alignment");
    let ir = module.ir_text();
    assert!(
        ir.contains("align 16"),
        "align 16 must attach on the param; got:\n{ir}"
    );
}

/// `align 0` is not a weaker alignment claim — LLVM has no encoding for
/// it and rejects the module at `verify()`, an abort a whole compilation
/// away from the site that computed the number. It must be refused here.
#[test]
fn test_apply_param_align_zero_is_a_shape_error() {
    let context = Context::new();
    let module = context.open_module("t");
    let f = defined_one_ptr_fn(&context, &module, "al0");

    let r = apply_param_align(context.types(), f, 0, 0);

    assert!(
        matches!(r, Err(IrError::Shape { .. })),
        "align 0 must be refused, got {r:?}"
    );
    let ir = module.ir_text();
    assert!(
        !ir.contains("align"),
        "a refused alignment must attach nothing; got:\n{ir}"
    );
}

/// A non-power-of-two alignment is equally unrepresentable: `align 3`
/// passes any "is it non-zero" check and still fails the verifier.
#[test]
fn test_apply_param_align_non_power_of_two_is_a_shape_error() {
    let context = Context::new();
    let module = context.open_module("t");
    let f = defined_one_ptr_fn(&context, &module, "al3");

    let r = apply_param_align(context.types(), f, 3, 0);

    assert!(
        matches!(r, Err(IrError::Shape { .. })),
        "align 3 must be refused, got {r:?}"
    );
}

/// The upper bound: LLVM stores an alignment as an exponent, so `2^32` is
/// the largest expressible value and anything past it is out of domain
/// even though it is a power of two.
#[test]
fn test_apply_param_align_above_llvm_maximum_is_a_shape_error() {
    let context = Context::new();
    let module = context.open_module("t");
    let f = defined_one_ptr_fn(&context, &module, "alhuge");

    let ok = apply_param_align(context.types(), f, MAX_ALIGN, 0);
    let too_big = apply_param_align(context.types(), f, MAX_ALIGN * 2, 0);

    assert!(ok.is_ok(), "2^32 is the largest expressible alignment");
    assert!(
        matches!(too_big, Err(IrError::Shape { .. })),
        "an alignment past 2^32 must be refused, got {too_big:?}"
    );
}

/// The return-position enum attributes (`nonnull`, `noundef`) attach on the
/// return slot of a pointer-returning function.
#[test]
fn test_apply_return_attr_nonnull_and_noundef_attach() {
    let context = Context::new();
    let module = context.open_module("t");
    let ptr = context.types().pointer();
    let f = module.declare_function("r", FnParams::new().fn_type(ptr), None);
    apply_return_attr(context.types(), f, AttrKind::Nonnull);
    apply_return_attr(context.types(), f, AttrKind::Noundef);
    let ir = module.ir_text();
    assert!(ir.contains("nonnull"), "return nonnull; got:\n{ir}");
    assert!(ir.contains("noundef"), "return noundef; got:\n{ir}");
}

/// A call-site parameter attribute (`align`) attaches on the call operand,
/// not the callee declaration — the shape the inline memcpy / memset
/// lowerings rely on. `set_call_site_conv` likewise round-trips.
#[test]
fn test_call_site_param_align_and_conv_round_trip() {
    const FASTCC: u32 = 8;
    let context = Context::new();
    let module = context.open_module("t");
    let ptr = context.types().pointer();

    let callee = module.declare_function(
        "g",
        FnParams::new().and(ptr).fn_type_void(context.types()),
        None,
    );
    let caller = module.declare_function(
        "f",
        FnParams::new().and(ptr).fn_type_void(context.types()),
        None,
    );
    let builder = context.open_builder();
    let ir = builder.ir();
    ir.position(ir.append_in(caller, "entry"));
    let arg = caller
        .param(0)
        .and_then(Value::as_pointer)
        .expect("caller has one pointer param");
    let site = ir
        .call(callee, &CallArgs::new().and(arg), "c")
        .expect("build call");
    apply_call_param_align(context.types(), site, 16, 0).expect("16 is a valid alignment");
    set_call_site_conv(site, FASTCC);
    ir.ret(None).expect("ret void");
    assert_eq!(site.call_convention(), FASTCC, "call conv round-trips");
    let ir = module.ir_text();
    assert!(
        ir.contains("align 16"),
        "call-site align 16 must attach on the operand; got:\n{ir}"
    );
}

/// The call-site form carries the same domain guard as the declaration
/// form: an inline memcpy / memset lowering that computed a `0` or an odd
/// alignment must be told at the site, not at `verify()`.
#[test]
fn test_apply_call_param_align_invalid_operand_is_a_shape_error() {
    let context = Context::new();
    let module = context.open_module("t");
    let ptr = context.types().pointer();

    let callee = module.declare_function(
        "g",
        FnParams::new().and(ptr).fn_type_void(context.types()),
        None,
    );
    let caller = module.declare_function(
        "f",
        FnParams::new().and(ptr).fn_type_void(context.types()),
        None,
    );
    let builder = context.open_builder();
    let ir = builder.ir();
    ir.position(ir.append_in(caller, "entry"));
    let arg = caller
        .param(0)
        .and_then(Value::as_pointer)
        .expect("caller has one pointer param");
    let site = ir
        .call(callee, &CallArgs::new().and(arg), "c")
        .expect("build call");

    let zero = apply_call_param_align(context.types(), site, 0, 0);
    let odd = apply_call_param_align(context.types(), site, 12, 0);

    ir.ret(None).expect("ret void");
    assert!(
        matches!(zero, Err(IrError::Shape { .. })),
        "call-site align 0 must be refused, got {zero:?}"
    );
    assert!(
        matches!(odd, Err(IrError::Shape { .. })),
        "call-site align 12 must be refused, got {odd:?}"
    );
    let ir = module.ir_text();
    assert!(
        !ir.contains("align"),
        "a refused alignment must attach nothing; got:\n{ir}"
    );
}

/// The `MemoryEffectSpec` packing is exact for every corner of the
/// four-location / four-access grid (`argmem`=0, `inaccessible`=1,
/// `errno`=2, `other`=3, each at bit `2*loc`) — the operand LLVM reads to
/// derive `memory(…)`. A wrong shift here silently mis-summarises every
/// runtime helper's memory effect (the `other`↔`errno` conflation this
/// grid now pins was exactly such a bug).
#[test]
fn test_memory_effect_pack_covers_the_grid() {
    let pack = |a, i, e, o| {
        MemoryEffectSpec {
            argmem: a,
            inaccessible: i,
            errno: e,
            other: o,
        }
        .pack()
    };
    let n = Access::None;
    // Empty: touches nothing.
    assert_eq!(pack(n, n, n, n), 0);
    // Each location in isolation, read then write (access bits 1 and 2),
    // at bit 2*loc — argmem@0, inaccessible@2, errno@4, other@6.
    assert_eq!(pack(Access::Read, n, n, n), 1);
    assert_eq!(pack(Access::Write, n, n, n), 2);
    assert_eq!(pack(n, Access::Read, n, n), 1 << 2);
    assert_eq!(pack(n, Access::Write, n, n), 2 << 2);
    assert_eq!(pack(n, n, Access::Read, n), 1 << 4);
    assert_eq!(pack(n, n, Access::Write, n), 2 << 4);
    assert_eq!(pack(n, n, n, Access::Read), 1 << 6);
    assert_eq!(pack(n, n, n, Access::Write), 2 << 6);
    // ReadWrite everywhere: 3 | (3<<2) | (3<<4) | (3<<6) = 255 (all ones).
    let rw = Access::ReadWrite;
    assert_eq!(pack(rw, rw, rw, rw), 255);
    // The registrar shape (argmem+inaccessible read-write, errno/other none).
    assert_eq!(pack(rw, rw, n, n), 15);
    // `other` (globals) must NOT collide with `errno`: an other-only Read
    // (64) and an errno-only Read (16) are distinct — confusing them would let
    // a ReadOnly callee under-claim globals.
    assert_ne!(pack(n, n, n, Access::Read), pack(n, n, Access::Read, n));
}

/// The `memory(…)` operand preserves the per-location access axis into the
/// printed IR: a whole-memory read spec (all four locations, INCLUDING
/// `other`/globals) collapses to LLVM's `memory(read)`, while an
/// argmem-only read lists only `argmem` — the two are distinguishable, and
/// crucially the whole-memory read is NOT mis-encoded as
/// `memory(argmem: read, inaccessiblemem: read, errnomem: read)` (globals
/// none) — the `other`→`errnomem` conflation bug this locks against.
#[test]
fn test_apply_fn_memory_effect_preserves_the_location_axis() {
    let context = Context::new();
    let module = context.open_module("t");
    let f_all = two_ptr_fn(&context, &module, "all");
    apply_fn_memory_effect(
        context.types(),
        f_all,
        MemoryEffectSpec {
            argmem: Access::Read,
            inaccessible: Access::Read,
            errno: Access::Read,
            other: Access::Read,
        },
    );
    let all_ir = f_all.text();
    // All four locations read → LLVM's whole-memory `memory(read)`, which
    // DOES cover globals. The buggy 3-slot pack printed
    // `memory(argmem: read, inaccessiblemem: read, errnomem: read)` (globals
    // omitted = none) — assert we do NOT emit that shape.
    assert!(
        all_ir.contains("memory(read)"),
        "whole-memory read must collapse to memory(read) (globals covered); got:\n{all_ir}"
    );
    assert!(
        !all_ir.contains("errnomem: read"),
        "whole-memory read must not degrade to a per-location list omitting globals; \
         got:\n{all_ir}"
    );
    let f_arg = two_ptr_fn(&context, &module, "arg");
    apply_fn_memory_effect(
        context.types(),
        f_arg,
        MemoryEffectSpec {
            argmem: Access::Read,
            inaccessible: Access::None,
            errno: Access::None,
            other: Access::None,
        },
    );
    let arg_ir = f_arg.text();
    assert!(
        arg_ir.contains("memory(argmem: read)"),
        "argmem-only read lists only argmem; got:\n{arg_ir}"
    );
    assert!(
        !arg_ir.contains("inaccessiblemem: read"),
        "argmem-only must not claim inaccessible read; got:\n{arg_ir}"
    );
}
