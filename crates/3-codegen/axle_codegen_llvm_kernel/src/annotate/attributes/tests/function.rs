//! Function-position attributes — kinds, memory effects, allocator kinds and `allocsize` — attached and read back out of the printed IR.

use crate::annotate::attributes::tests::*;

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

/// The `MemoryEffectSpec` packing is exact for every corner of the
/// four-location / four-access grid (`argmem`=0, `inaccessible`=1,
/// `errno`=2, `other`=3, each at bit `2*loc`) — the operand LLVM reads to
/// derive `memory(…)`. A wrong shift here silently mis-summarises every
/// runtime helper's memory effect (an `other`↔`errno` conflation is exactly
/// such a bug, which this grid pins).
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

/// The valued-attribute spellings are a closed table with no duplicates: two
/// constants holding one word would route two differently-named attributes to
/// one LLVM id, and the printed IR would read exactly like the intended table.
/// The set is small and closed, so every pair is named.
#[test]
fn test_valued_attribute_spellings_are_pairwise_distinct() {
    let spellings = [
        LL_ALLOCSIZE,
        LL_ALLOCKIND,
        LL_MEMORY,
        LL_DEREFERENCEABLE,
        LL_DEREFERENCEABLE_OR_NULL,
        LL_ALIGN,
    ];
    for (i, first) in spellings.iter().enumerate() {
        for second in &spellings[i + 1..] {
            assert_ne!(
                first, second,
                "two valued attributes share the spelling {first:?}"
            );
        }
    }
}
