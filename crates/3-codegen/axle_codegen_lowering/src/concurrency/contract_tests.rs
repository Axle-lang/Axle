//! The `spawn` / `await` handle-ABI contract, pinned.
//!
//! Four mechanisms carry a value across the uniform `i64` handle slot, and a
//! drift in any of them is silent: the `HirType` → `Abi64Encoding` projection
//! (`abi64_map`), the widen / narrow pair it drives, the spawn args struct, and
//! the door picking the runtime entry per backing. Each corrupts a value across
//! a thread boundary far from its cause, so each is asserted here.
//!
//! `HirType::is_handle_portable` is the exhaustive `match` (in `classify/storage.rs`)
//! that sema's E0729 gate and [`abi64_map`](super::abi64_map) both read, and
//! [`every_hir_type_variant`] lists one representative per variant to drive
//! through it. Both halves are needed: the match makes a new variant a compile
//! error, the list's asserted length makes a dropped representative a red test.
//!
//! Integer rows are read numerically, because an integer cast of a constant
//! folds to a `ConstantInt`; a widened float is a `bitcast` expression, so float
//! rows compare printed IR instead.

use std::collections::HashSet;

use axle_common::{abi::symbol, IntBits};
use axle_diagnostics::Span;
use axle_hir_core::ids::{ArenaId, HirNodeId, TypeId};
use axle_hir_core::positions::TypeParamIndex;
use axle_hir_core::ty::{ArraySize, BoundedWindow, FnAbi, FunctionSig, HirType};
use axle_hir_core::verdict::SpawnRuntime;

use axle_hir::expr::{ArgHandover, HirExpr, HirExprKind};
use axle_hir::program::{HirProgram, HirTypeDef};
use axle_hir_exports::StdlibMetadata;

use axle_codegen_llvm_kernel::calls::FnParams;
use axle_codegen_llvm_kernel::ir::{Context, Value};
use axle_codegen_llvm_kernel::types::{FloatBits, IntRepr, Packing, Repr};
use axle_codegen_llvm_kernel::widths::{Abi64Encoding, SignFill};

use super::abi64_map::abi64_encoding_of;
use super::await_op::narrow_i64_to_hir_type;
use super::launch::args_plan::{lower_arg_types, SpawnArgsPlan};
use super::launch::spawn_args_layout::SpawnArgsLayout;
use super::launch::spawn_door::SpawnDoor;
use super::launch::thunk::widen_value_to_i64;
use crate::{labels, CodegenOptions, ProgramCodegen};

/// A bare `ProgramCodegen` over `hir`, with no probe function declared yet.
fn bare_cg<'ctx, 'hir>(
    context: &'ctx Context,
    hir: &'hir HirProgram,
) -> ProgramCodegen<'ctx, 'hir> {
    ProgramCodegen::new_with_opts(
        context,
        "handle_contract_test",
        StdlibMetadata::empty(),
        hir,
        CodegenOptions::default(),
    )
    .expect("ProgramCodegen::new_with_opts must succeed")
}

/// [`bare_cg`] positioned in a fresh `void()` probe entry block, for the helpers
/// that emit statements and no value.
fn probe_cg<'ctx, 'hir>(
    context: &'ctx Context,
    hir: &'hir HirProgram,
) -> ProgramCodegen<'ctx, 'hir> {
    let cg = bare_cg(context, hir);
    let f = cg.mcg.module.declare_function(
        "probe",
        FnParams::new().fn_type_void(context.types()),
        None,
    );
    let entry = cg.ir().append_in(f, "entry");
    cg.ir().position(entry);
    cg
}

/// [`bare_cg`] positioned in a fresh `i64()` probe entry block, so a widened
/// value can be returned and read back out of the printed IR.
fn probe_cg_slot<'ctx, 'hir>(
    context: &'ctx Context,
    hir: &'hir HirProgram,
) -> ProgramCodegen<'ctx, 'hir> {
    let cg = bare_cg(context, hir);
    let i64_ty = cg.types().int(IntBits::B64);
    let f = cg
        .mcg
        .module
        .declare_function("probe_slot", FnParams::new().fn_type(i64_ty), None);
    let entry = cg.ir().append_in(f, "entry");
    cg.ir().position(entry);
    cg
}

/// [`probe_cg`] with `user`'s struct registered in the type mapper.
///
/// A bare probe runs no `decl_types` pass, so without this `HirType::User`
/// maps to the unresolved-type error rather than to a struct.
fn probe_cg_with_user_class<'ctx, 'hir>(
    context: &'ctx Context,
    hir: &'hir HirProgram,
    user: TypeId,
) -> ProgramCodegen<'ctx, 'hir> {
    let mut cg = probe_cg(context, hir);
    let st = cg.types().named_struct("Point");
    st.set_body(&[cg.types().int(IntBits::B32).into()], Packing::Padded);
    cg.mcg.type_mapper.register_user_type(user, st);
    cg
}

/// A minimal class definition — the carrier for a synthesised user type.
fn class_def(name: &str) -> HirTypeDef {
    HirTypeDef::Class {
        name: name.into(),
        base: None,
        traits: vec![],
        fields: vec![],
        methods: vec![],
        type_params: vec![],
        type_args: vec![],
        template_id: None,
        span: Span::dummy(),
        facts: Default::default(),
    }
}

/// A program declaring one non-handle class, and the id it was registered under.
///
/// A dummy takes slot 0, so the class is never [`TypeId`]'s unresolved
/// sentinel.
fn hir_with_user_class() -> (HirProgram, TypeId) {
    let mut hir = HirProgram::new();
    hir.add_type(class_def("Dummy"));
    let point = hir.add_type(class_def("Point"));
    (hir, point)
}

/// One named representative of every `HirType` variant.
///
/// `test_abi64_map_classifies_every_hir_type_variant` asserts they are distinct
/// and number exactly the enum's arity. The classifying `match` compiles
/// whether or not a variant is represented here, so the tie to the enum is held
/// twice: by that literal count, and by `axle_internal_lint`'s
/// `handle-slot-list-arity`, which compares the variants the classifier names
/// with the rows below.
fn every_hir_type_variant(user: TypeId) -> Vec<(&'static str, HirType)> {
    vec![
        ("Unit", HirType::Unit),
        ("Bool", HirType::Bool),
        ("Char", HirType::Char),
        ("I8", HirType::I8),
        ("I16", HirType::I16),
        ("I32", HirType::I32),
        ("I64", HirType::I64),
        ("U8", HirType::U8),
        ("U16", HirType::U16),
        ("U32", HirType::U32),
        ("U64", HirType::U64),
        ("F32", HirType::F32),
        ("F64", HirType::F64),
        ("String", HirType::String),
        ("HeapOwned", HirType::HeapOwned(Box::new(HirType::I32))),
        ("HeapShared", HirType::HeapShared(Box::new(HirType::I32))),
        ("HeapWeak", HirType::HeapWeak(Box::new(HirType::I32))),
        ("Borrow", HirType::Borrow(Box::new(HirType::I32))),
        (
            "ArenaRef",
            HirType::ArenaRef(Box::new(HirType::I32), ArenaId::new(0)),
        ),
        ("Ptr", HirType::Ptr(None)),
        ("User", HirType::User(user)),
        (
            "TraitObject",
            HirType::TraitObject {
                trait_id: user,
                args: Vec::new(),
            },
        ),
        (
            "Array",
            HirType::Array {
                elem: Box::new(HirType::I32),
                size: ArraySize::Static(4),
            },
        ),
        (
            "Tuple",
            HirType::Tuple(vec![HirType::I32, HirType::I64].into()),
        ),
        (
            "Function",
            HirType::Function(FunctionSig {
                params: vec![],
                return_type: Box::new(HirType::Unit),
                is_variadic: false,
                abi: FnAbi::default(),
            }),
        ),
        ("Future", HirType::Future(Box::new(HirType::I32))),
        ("Nullable", HirType::Nullable(Box::new(HirType::I32))),
        ("Range", HirType::Range(Box::new(HirType::I32))),
        (
            "Bounded",
            HirType::Bounded {
                base: Box::new(HirType::U8),
                window: BoundedWindow { lo: 0, hi: 9 },
            },
        ),
        (
            "Vec",
            HirType::Vec {
                elem: Box::new(HirType::F32),
                lanes: 4,
            },
        ),
        ("TypeParam", HirType::TypeParam(TypeParamIndex::new(0))),
        ("Error", HirType::Error),
    ]
}

/// Widen a constant integer of `ty` into the slot, narrow it back and widen
/// again, answering both slot contents.
///
/// An extension the two directions disagree about shows as two different
/// numbers. Integer casts only: those fold to the `ConstantInt` that
/// `zero_extended` reads (see the module note).
fn integer_slot_round_trip<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ty: &HirType,
    input: Value<'ctx>,
) -> (u64, u64) {
    let widened = widen_value_to_i64(cg, Some(input), ty)
        .unwrap_or_else(|e| panic!("widen must carry {ty:?}: {e:?}"));
    let slot = widened.zero_extended().unwrap_or_else(|| {
        panic!("the integer cast of a constant {ty:?} must fold to a slot value")
    });
    let narrowed = narrow_i64_to_hir_type(cg, widened, ty)
        .unwrap_or_else(|e| panic!("narrow must carry {ty:?} (widen does): {e:?}"));
    let reencoded = widen_value_to_i64(cg, Some(narrowed), ty)
        .unwrap_or_else(|e| panic!("re-widen must carry the narrowed {ty:?}: {e:?}"));
    let again = reencoded
        .zero_extended()
        .unwrap_or_else(|| panic!("re-widen of a constant {ty:?} must fold to a slot value"));
    (slot, again)
}

/// Widen `input` into the slot and narrow it back, asserting the transport lands
/// on the LLVM type it started from.
///
/// Type-exactness only, the half a one-sided change breaks; values are not
/// read (see the module note).
fn assert_transport_round_trip<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ty: &HirType,
    input: Value<'ctx>,
) {
    let expected = input.repr();
    let widened = widen_value_to_i64(cg, Some(input), ty)
        .unwrap_or_else(|e| panic!("widen must carry {ty:?}: {e:?}"));
    assert_eq!(
        widened.bits(),
        64,
        "the handle ABI is one 64-bit slot — widen({ty:?}) must produce an i64"
    );
    let narrowed = narrow_i64_to_hir_type(cg, widened, ty)
        .unwrap_or_else(|e| panic!("narrow must carry {ty:?} (widen does): {e:?}"));
    assert_eq!(
        narrowed.repr(),
        expected,
        "narrow(widen(v : {ty:?})) must land back on the widen side's input LLVM type"
    );
}

/// The printed IR of a probe whose whole body widens `f`-as-`ty` into the slot and
/// returns it.
///
/// Comparing two of these answers a value question (*does `-0.0` reach the slot
/// as other than `+0.0`?*) whether or not LLVM folds the bitcast.
fn widened_operand_ir(hir: &HirProgram, ty: &HirType, f: f64) -> String {
    let context = Context::new();
    let mut cg = probe_cg_slot(&context, hir);
    let input: Value = match ty {
        HirType::F32 => cg.types().float(FloatBits::B32).const_value(f).into(),
        _ => cg.types().float(FloatBits::B64).const_value(f).into(),
    };
    let widened = widen_value_to_i64(&mut cg, Some(input), ty)
        .unwrap_or_else(|e| panic!("widen must carry {ty:?}: {e:?}"));
    cg.ir()
        .ret(Some(widened.into()))
        .expect("terminate the widened-operand probe");
    cg.mcg
        .module
        .verify()
        .expect("the widened-operand probe must verify");
    cg.mcg.module.ir_text()
}

/// The slot projection and the handle-portability SSOT admit the same variants:
/// one wider than the other is either a program that clears E0729 and dies in
/// codegen, or a feature sema refuses for nothing.
#[test]
fn test_abi64_map_classifies_every_hir_type_variant() {
    let (hir, point) = hir_with_user_class();
    let context = Context::new();
    let cg = probe_cg_with_user_class(&context, &hir, point);

    let variants = every_hir_type_variant(point);
    let distinct: HashSet<_> = variants
        .iter()
        .map(|(_, ty)| std::mem::discriminant(ty))
        .collect();
    assert_eq!(
        distinct.len(),
        variants.len(),
        "the representatives must name distinct variants — a duplicate is a variant the sweep never reaches"
    );

    for (name, ty) in &variants {
        assert_eq!(
            abi64_encoding_of(&cg, ty).is_some(),
            ty.is_handle_portable(),
            "{name} ({ty:?}): the codegen projection and the handle-portability SSOT must admit the same set"
        );
    }
    // A literal because `core::mem::variant_count` is unstable, kept beside the
    // lint rule: the rule reads the source, this reads the list the test ran.
    assert_eq!(
        variants.len(),
        32,
        "one row per HirType variant — grow this count in lock-step with the enum"
    );
}

/// Every variant the SSOT admits must cross the slot in both directions, and
/// every variant it refuses must be refused by both — the set the round trip
/// accepts *is* the set E0729 lets through.
///
/// Both halves are counted against a literal, so a sweep over an empty list
/// cannot pass.
#[test]
fn test_handle_slot_accepts_exactly_the_variants_the_gate_admits() {
    let (hir, point) = hir_with_user_class();
    let context = Context::new();
    let mut cg = probe_cg_with_user_class(&context, &hir, point);

    let variants = every_hir_type_variant(point);
    let mut admitted = 0usize;
    let mut refused = 0usize;

    for (name, ty) in &variants {
        let slot_zero = cg.types().int(IntBits::B64).const_zero();
        if ty.is_handle_portable() {
            let mapped = cg.mcg.type_mapper.map(ty).unwrap_or_else(|e| {
                panic!("{name} ({ty:?}) is admitted by the SSOT so the mapper must know it: {e:?}")
            });
            let input = cg
                .undef_of(mapped)
                .unwrap_or_else(|e| panic!("undef of {name}'s LLVM shape must exist: {e:?}"));
            let widened = widen_value_to_i64(&mut cg, Some(input), ty).unwrap_or_else(|e| {
                panic!("{name} ({ty:?}) is admitted but the widen refuses it: {e:?}")
            });
            assert_eq!(
                widened.bits(),
                64,
                "{name} must cross the slot as one i64, whatever its own width"
            );
            let narrowed = narrow_i64_to_hir_type(&mut cg, widened, ty)
                .unwrap_or_else(|e| panic!("{name} ({ty:?}) widens but does not narrow: {e:?}"));
            assert_eq!(
                narrowed.repr(),
                mapped,
                "{name}: the await side must land on the shape the spawn side encoded"
            );
            admitted += 1;
        } else {
            assert!(
                widen_value_to_i64(&mut cg, Some(slot_zero.into()), ty).is_err(),
                "{name} ({ty:?}) is refused by E0729 but the widen accepts it — a program sema rejects would be emitted anyway"
            );
            assert!(
                narrow_i64_to_hir_type(&mut cg, slot_zero, ty).is_err(),
                "{name} ({ty:?}) is refused by E0729 but the narrow accepts it — a handle nothing can mint would still decode"
            );
            refused += 1;
        }
    }

    assert_eq!(
        admitted, 25,
        "the portable half of HirType: every scalar (a bounded integer included), \
         pointer-shaped and boxable composite"
    );
    assert_eq!(
        refused, 7,
        "the half E0729 refuses: Vec, Function, Future, Nullable, Range, TypeParam, Error"
    );

    cg.ir().ret(None).expect("terminate probe");
    cg.mcg
        .module
        .verify()
        .expect("the acceptance sweep's IR must verify");
}

/// Each integer scalar must reach the slot under the extension its own width and
/// signedness demand: sign-extension for the signed widths, or `-1i8` lands in the
/// slot as `0x80` and narrows back to `+128`; zero-extension for the unsigned
/// ones, or `u32::MAX` sign-extends to all-ones and reads back as `-1`.
///
/// The expected slot is stated per case, so the rule is pinned and not merely
/// the two directions' agreement.
#[test]
fn test_handle_slot_extends_each_integer_by_its_own_extension_rule() {
    let context = Context::new();
    let hir = HirProgram::default();
    let mut cg = probe_cg(&context, &hir);

    let cases: Vec<(HirType, IntRepr<'_>, bool, u64, u64)> = vec![
        // (type, LLVM shape, signed?, constant bit pattern, expected slot)
        (
            HirType::I8,
            cg.types().int(IntBits::B8),
            true,
            0x80,
            0xFFFF_FFFF_FFFF_FF80,
        ),
        (HirType::I8, cg.types().int(IntBits::B8), true, 0x7F, 0x7F),
        (
            HirType::I16,
            cg.types().int(IntBits::B16),
            true,
            0x8000,
            0xFFFF_FFFF_FFFF_8000,
        ),
        (
            HirType::I16,
            cg.types().int(IntBits::B16),
            true,
            0x7FFF,
            0x7FFF,
        ),
        (
            HirType::I32,
            cg.types().int(IntBits::B32),
            true,
            0x8000_0000,
            0xFFFF_FFFF_8000_0000,
        ),
        (
            HirType::I32,
            cg.types().int(IntBits::B32),
            true,
            0x7FFF_FFFF,
            0x7FFF_FFFF,
        ),
        // Slot-wide already: pins the identity extension.
        (
            HirType::I64,
            cg.types().int(IntBits::B64),
            true,
            0x8000_0000_0000_0000,
            0x8000_0000_0000_0000,
        ),
        (
            HirType::I64,
            cg.types().int(IntBits::B64),
            true,
            0x7FFF_FFFF_FFFF_FFFF,
            0x7FFF_FFFF_FFFF_FFFF,
        ),
        (HirType::U8, cg.types().int(IntBits::B8), false, 0xFF, 0xFF),
        (
            HirType::U16,
            cg.types().int(IntBits::B16),
            false,
            0xFFFF,
            0xFFFF,
        ),
        (
            HirType::U32,
            cg.types().int(IntBits::B32),
            false,
            0xFFFF_FFFF,
            0xFFFF_FFFF,
        ),
        (
            HirType::U64,
            cg.types().int(IntBits::B64),
            false,
            u64::MAX,
            u64::MAX,
        ),
        // A `char` is a Unicode scalar: the largest is U+10FFFF, never negative.
        (
            HirType::Char,
            cg.types().int(IntBits::B32),
            false,
            0x0010_FFFF,
            0x0010_FFFF,
        ),
        (HirType::Bool, cg.types().bool(), false, 1, 1),
        (HirType::Bool, cg.types().bool(), false, 0, 0),
    ];

    for (ty, repr, signed, pattern, expected) in &cases {
        let fill = if *signed {
            SignFill::SignExtended
        } else {
            SignFill::Zeroed
        };
        let input: Value = repr.const_bits(*pattern, fill).into();
        let (slot, again) = integer_slot_round_trip(&mut cg, ty, input);
        assert_eq!(
            slot, *expected,
            "{ty:?} ({pattern:#x}) must reach the slot as {expected:#x}, not {slot:#x}"
        );
        assert_eq!(
            again, slot,
            "{ty:?} must survive widen → narrow → widen with the same slot"
        );
    }

    cg.ir().ret(None).expect("terminate probe");
    cg.mcg
        .module
        .verify()
        .expect("the integer round-trip IR must verify");
}

/// A float rides the slot as its **bit pattern**, so `-0.0` keeps its sign and
/// a NaN stays a NaN. Through `fptosi`, both zeros would print as the same
/// `i64 0`; the absence of every numeric-conversion opcode pins the NaN half.
#[test]
fn test_handle_slot_transports_float_bits_not_a_numeric_conversion() {
    let hir = HirProgram::default();

    // Assert the seeds really are hostile, so the test cannot pass vacuously.
    let context = Context::new();
    let mut cg = probe_cg(&context, &hir);
    for (label, ty, f, want_nan) in [
        ("f64 -0.0", HirType::F64, -0.0f64, false),
        ("f32 -0.0", HirType::F32, -0.0f64, false),
        ("f64 NaN", HirType::F64, f64::NAN, true),
        ("f32 NaN", HirType::F32, f64::NAN, true),
    ] {
        let repr = match ty {
            HirType::F32 => cg.types().float(FloatBits::B32),
            _ => cg.types().float(FloatBits::B64),
        };
        let read = repr
            .const_value(f)
            .constant()
            .unwrap_or_else(|| panic!("a freshly minted {label} constant must read back"));
        assert!(
            if want_nan {
                read.is_nan()
            } else {
                read == 0.0 && read.is_sign_negative()
            },
            "the {label} seed must really be hostile, not merely close to it"
        );
    }

    for (ty, f) in [
        (HirType::F64, -0.0f64),
        (HirType::F64, f64::NAN),
        (HirType::F64, f64::MIN_POSITIVE),
        (HirType::F32, -0.0f64),
        (HirType::F32, 1.5f64),
        (HirType::F32, f64::NAN),
    ] {
        let repr = match ty {
            HirType::F32 => cg.types().float(FloatBits::B32),
            _ => cg.types().float(FloatBits::B64),
        };
        assert_transport_round_trip(&mut cg, &ty, repr.const_value(f).into());
    }
    cg.ir().ret(None).expect("terminate probe");
    cg.mcg
        .module
        .verify()
        .expect("the float round-trip IR must verify");

    for ty in [HirType::F64, HirType::F32] {
        let plus_zero = widened_operand_ir(&hir, &ty, 0.0);
        let minus_zero = widened_operand_ir(&hir, &ty, -0.0);
        assert!(
            plus_zero.contains("ret i64"),
            "{ty:?}: the probe must return the widened slot — IR:\n{plus_zero}"
        );
        assert_ne!(
            plus_zero, minus_zero,
            "{ty:?}: -0.0 and +0.0 must reach the slot as different bit patterns — a numeric conversion, or a fold to the null constant, would print them identically"
        );
        let nan = widened_operand_ir(&hir, &ty, f64::NAN);
        assert_ne!(
            nan, plus_zero,
            "{ty:?}: a NaN must reach the slot as its own pattern, not as a finite value"
        );
        for opcode in ["fptosi", "fptoui", "sitofp", "uitofp"] {
            assert!(
                !plus_zero.contains(opcode),
                "{ty:?}: a float crosses the slot by its bits — {opcode} is a numeric conversion and must not appear — IR:\n{plus_zero}"
            );
        }
    }
}

/// Every pointer-shaped type must carry a null address through the slot and narrow
/// back to a pointer — the sentinel an absent reference takes, and the one value
/// whose corruption is a wild dereference.
#[test]
fn test_handle_slot_carries_a_null_pointer_as_a_pointer() {
    let context = Context::new();
    let hir = HirProgram::default();
    let mut cg = probe_cg(&context, &hir);

    let pointer_shaped = [
        HirType::String,
        HirType::Ptr(None),
        HirType::HeapOwned(Box::new(HirType::I32)),
        HirType::HeapShared(Box::new(HirType::I32)),
        HirType::HeapWeak(Box::new(HirType::I32)),
        HirType::Borrow(Box::new(HirType::I32)),
        HirType::ArenaRef(Box::new(HirType::I32), ArenaId::new(0)),
    ];

    for ty in &pointer_shaped {
        let null: Value = cg.pointer_type().const_null().into();
        assert_transport_round_trip(&mut cg, ty, null);
    }

    cg.ir().ret(None).expect("terminate probe");
    cg.mcg
        .module
        .verify()
        .expect("the pointer round-trip IR must verify");
}

/// A boxed composite lands back on its own LLVM type for a *defined* all-zero
/// value — the case the `undef`-based sweep cannot reach, an `undef` having no
/// field values to swap.
#[test]
fn test_handle_box_transports_a_zero_filled_struct() {
    let context = Context::new();
    let hir = HirProgram::default();
    let mut cg = probe_cg(&context, &hir);

    let tuple_ty = HirType::Tuple(vec![HirType::I32, HirType::I64].into());
    let tuple_llvm = cg.types().struct_of(
        &[
            cg.types().int(IntBits::B32).into(),
            cg.types().int(IntBits::B64).into(),
        ],
        Packing::Padded,
    );
    assert_eq!(
        cg.mcg.type_mapper.map(&tuple_ty).ok(),
        Some(tuple_llvm.into()),
        "the probe's own struct must be the one the mapper builds for this tuple"
    );

    let mapped = cg
        .mcg
        .type_mapper
        .map(&tuple_ty)
        .expect("the tuple must map");
    let widened = widen_value_to_i64(&mut cg, Some(tuple_llvm.const_zero().into()), &tuple_ty)
        .expect("a zero-filled tuple must box");
    assert_eq!(
        widened.bits(),
        64,
        "a boxed composite crosses as the box address in the one i64 slot"
    );
    let narrowed = narrow_i64_to_hir_type(&mut cg, widened, &tuple_ty)
        .expect("the box a zero-filled tuple was stored in must unbox");
    assert_eq!(
        narrowed.repr(),
        mapped,
        "unboxing must land back on the composite's own LLVM type, fields in order"
    );

    cg.ir().ret(None).expect("terminate probe");
    cg.mcg
        .module
        .verify()
        .expect("the composite round-trip IR must verify");
}

/// The heap args struct a spawn site packs into must place each field at the
/// offset the target ABI gives it, and its size must be the field end padded to
/// the struct's alignment. The oracle is an independent align-up.
#[test]
fn test_spawn_args_layout_places_each_field_at_its_abi_offset() {
    let context = Context::new();
    let hir = HirProgram::default();
    let cg = probe_cg(&context, &hir);

    let i32_repr: Repr = cg.types().int(IntBits::B32).into();
    let i64_repr: Repr = cg.types().int(IntBits::B64).into();
    let f64_repr: Repr = cg.types().float(FloatBits::B64).into();
    let ptr_repr: Repr = cg.pointer_type().into();
    let nested: Repr = cg
        .types()
        .struct_of(&[i64_repr, i32_repr], Packing::Padded)
        .into();
    // A mixed list: an integer, a float, a pointer, a raw i64 handle and a nested
    // aggregate — every alignment class a spawn can pack.
    let field_tys = vec![i32_repr, f64_repr, ptr_repr, i64_repr, nested];

    let layout = SpawnArgsLayout::from_arg_types(cg.types(), &field_tys);
    assert!(
        !layout.struct_ty.is_packed(),
        "the args struct must use natural alignment — a packed struct puts field i at an offset the field's own load does not assume"
    );
    assert_eq!(
        layout.struct_ty.field_count() as usize,
        field_tys.len(),
        "the struct must carry one field per argument"
    );
    assert_eq!(
        layout.field_tys, field_tys,
        "the layout must mirror the argument list 1:1 and in order"
    );

    let abi = cg.abi_layout();
    let mut expected_offset = 0u64;
    let mut struct_align = 1u64;
    for (i, field) in field_tys.iter().enumerate() {
        let align = u64::from(abi.abi_alignment(*field));
        expected_offset = expected_offset.div_ceil(align) * align;
        assert_eq!(
            abi.offset_of_element(layout.struct_ty, i as u32),
            Some(expected_offset),
            "field {i} ({field:?}) must sit at its ABI-aligned offset {expected_offset}, not where the previous field ended"
        );
        expected_offset += abi.abi_size(*field);
        struct_align = struct_align.max(align);
    }
    assert_eq!(
        abi.abi_size(layout.struct_ty),
        expected_offset.div_ceil(struct_align) * struct_align,
        "the struct size must be the field end padded to the struct's alignment"
    );
}

/// Each argument's handover, value, type and LLVM shape stay together, in the
/// argument's order: the frame and the worker read the same pairing.
#[test]
fn test_spawn_args_plan_handed_pairs_each_argument_with_its_handover_and_value() {
    let context = Context::new();
    let hir = HirProgram::default();
    let cg = probe_cg(&context, &hir);
    let exprs = [
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(3),
        ),
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::String,
            HirExprKind::NullLiteral,
        ),
    ];
    let lent = ArgHandover::Lent;
    let abandoned = ArgHandover::Abandoned;
    let i32_repr: Repr = cg.types().int(IntBits::B32).into();
    let ptr_repr: Repr = cg.pointer_type().into();
    let plan = SpawnArgsPlan {
        arg_exprs: &exprs,
        arg_llvm_tys: vec![i32_repr, ptr_repr],
        handover: vec![&lent, &abandoned],
        roots: Vec::new(),
    };
    let scalar: Value = cg
        .ir()
        .const_exact(cg.types().int(IntBits::B32), 3)
        .expect("an i32 constant must build")
        .into();
    let pointer: Value = cg.pointer_type().const_null().into();
    let values = [scalar, pointer];

    let handed = plan.handed(&values);

    assert_eq!(handed.len(), 2, "one handed argument per spawn argument");
    assert!(
        matches!(handed[0].handover, ArgHandover::Lent),
        "the first argument keeps its own handover"
    );
    assert!(
        matches!(handed[1].handover, ArgHandover::Abandoned),
        "the second argument keeps its own handover, not the first's"
    );
    assert_eq!(
        handed[0]
            .value
            .as_int()
            .and_then(|value| value.zero_extended()),
        Some(3),
        "each argument is paired with its own value"
    );
    assert!(
        matches!(handed[1].ty, HirType::String),
        "each argument carries its own HIR type"
    );
    assert_eq!(
        handed[0].repr, i32_repr,
        "each argument carries its own LLVM shape"
    );
    assert_eq!(
        handed[1].repr, ptr_repr,
        "each argument carries its own LLVM shape"
    );
}

/// Each spawn argument lowers to the LLVM shape the ABI names; a handle class
/// lowered to a pointer would be unpacked by the thunk at the wrong width.
#[test]
fn test_spawn_args_plan_maps_a_mixed_hir_arg_list_in_order() {
    let mut hir = HirProgram::new();
    let socket = hir.add_type(class_def("Socket"));
    hir.add_stdlib_handle_class(socket);

    let context = Context::new();
    let cg = probe_cg(&context, &hir);

    let arg_tys = [
        HirType::I32,
        HirType::F64,
        HirType::String,
        HirType::User(socket),
        HirType::Tuple(vec![HirType::I32, HirType::I64].into()),
    ];
    let args: Vec<HirExpr> = arg_tys
        .iter()
        .map(|ty| {
            HirExpr::new(
                HirNodeId::default(),
                Span::dummy(),
                ty.clone(),
                HirExprKind::NullLiteral,
            )
        })
        .collect();

    let reps = lower_arg_types(&cg, &args).expect("a mixed argument list must lower");
    assert_eq!(reps.len(), arg_tys.len(), "one LLVM shape per argument");

    let expected: Vec<Repr> = vec![
        cg.types().int(IntBits::B32).into(),
        cg.types().float(FloatBits::B64).into(),
        cg.pointer_type().into(),
        cg.types().int(IntBits::B64).into(),
        cg.types()
            .struct_of(
                &[
                    cg.types().int(IntBits::B32).into(),
                    cg.types().int(IntBits::B64).into(),
                ],
                Packing::Padded,
            )
            .into(),
    ];
    for (i, (got, want)) in reps.iter().zip(expected.iter()).enumerate() {
        let declared = arg_tys.get(i).expect("one declared type per argument");
        assert_eq!(
            got, want,
            "argument {i} ({declared:?}) must lower to {want:?}, not {got:?}"
        );
    }

    let layout = SpawnArgsLayout::from_arg_types(cg.types(), &reps);
    assert_eq!(
        layout.field_tys, reps,
        "the args struct must take the lowered shapes in the argument's order"
    );
    assert_eq!(layout.struct_ty.field_count() as usize, arg_tys.len());
}

/// A launch has three backings — a pooled `spawn` task, a started OS thread and a
/// prepared one — and the door must send each to *its own* runtime entry under its
/// own IR label: the three are ABI-identical, so a wrong one would still run.
#[test]
fn test_spawn_door_routes_each_runtime_to_its_own_entry_and_label() {
    let task = SpawnDoor::of(SpawnRuntime::Task);
    assert_eq!(
        task.symbol,
        symbol::TASK_SPAWN_RELEASING,
        "spawn must reach the pooled-stack task entry that takes its result's release"
    );
    assert_eq!(task.label, labels::LL_TASK_SPAWN_CALL);

    let thread = SpawnDoor::of(SpawnRuntime::OsThread);
    assert_eq!(
        thread.symbol,
        symbol::THREAD_SPAWN,
        "Thread::run must reach the OS-thread entry"
    );
    assert_eq!(thread.label, labels::LL_THREAD_SPAWN_CALL);

    assert_ne!(
        task.symbol, thread.symbol,
        "the two backings must not resolve to the same runtime entry"
    );

    let created = SpawnDoor::of(SpawnRuntime::OsThreadCreated);
    assert_eq!(
        created.symbol,
        symbol::THREAD_CREATE,
        "Thread::create must prepare the thread, not start it"
    );
    assert_eq!(created.label, labels::LL_THREAD_CREATE_CALL);
    assert_ne!(
        created.symbol, thread.symbol,
        "a created thread must not start before its run()"
    );
    let machine = SpawnDoor::of(SpawnRuntime::Coroutine);
    assert_eq!(
        machine.symbol,
        symbol::CORO_LAUNCH,
        "a spawn with no stack must launch its machine, not mint a task block"
    );
    assert_eq!(machine.label, labels::LL_CORO_LAUNCH_CALL);
    let doors = [task, thread, created, machine];
    let door_symbols: HashSet<_> = doors.iter().map(|d| d.symbol).collect();
    let door_labels: HashSet<_> = doors.iter().map(|d| d.label).collect();
    assert_eq!(
        door_symbols.len(),
        doors.len(),
        "the three backings must reach three runtime entries"
    );
    assert_eq!(
        door_labels.len(),
        doors.len(),
        "the three backings must be told apart in the emitted IR"
    );

    let context = Context::new();
    let hir = HirProgram::default();
    let mut cg = probe_cg(&context, &hir);
    for door in doors {
        cg.declare_runtime(door.symbol)
            .unwrap_or_else(|e| panic!("`{}` must be a catalogued entry: {e:?}", door.symbol));
    }
    cg.ir().ret(None).expect("terminate probe");
    cg.mcg
        .module
        .verify()
        .expect("the declared entries must form a valid module");
}

/// A stdlib handle class rides the slot as its `i64` handle whether spelled
/// bare or wrapped in a tier; a plain class takes the box.
#[test]
fn test_abi64_map_gives_a_bare_and_a_wrapped_handle_class_one_encoding() {
    let mut hir = HirProgram::new();
    hir.add_type(class_def("Dummy"));
    let socket = hir.add_type(class_def("Socket"));
    hir.add_stdlib_handle_class(socket);
    let point = hir.add_type(class_def("Point"));

    let context = Context::new();
    let cg = probe_cg(&context, &hir);
    let handle = Some(Abi64Encoding::SignedInt { bits: 64 });
    let bare = HirType::User(socket);
    let spellings = [
        bare.clone(),
        HirType::HeapOwned(Box::new(bare.clone())),
        HirType::HeapShared(Box::new(bare.clone())),
        HirType::Borrow(Box::new(bare.clone())),
        HirType::ArenaRef(Box::new(bare), ArenaId::new(0)),
    ];
    for ty in &spellings {
        assert_eq!(
            abi64_encoding_of(&cg, ty),
            handle,
            "{ty:?}: a handle class crosses as its i64 handle however it is spelled"
        );
    }
    assert_eq!(
        abi64_encoding_of(&cg, &HirType::User(point)),
        Some(Abi64Encoding::Boxed),
        "a class that is no handle is a composite and takes the box"
    );
}
