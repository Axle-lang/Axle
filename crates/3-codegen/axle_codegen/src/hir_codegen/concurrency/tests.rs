//! Symmetry tests for the i64 handle round-trip:
//! `thunk::widen_value_to_i64` (spawn side) and
//! `await_op::narrow_i64_to_hir_type` (await side) must handle exactly
//! the same set of `HirType`s — every type one carries the other must
//! too, and the narrow of a widen must land back on the exact LLVM
//! type the widen consumed. Each test drives the pair directly on a
//! bare `ProgramCodegen` probe function and proves the emitted IR
//! with `module.verify()`.

use super::await_op::narrow_i64_to_hir_type;
use super::thunk::widen_value_to_i64;
use crate::hir_codegen::{CodegenOptions, ProgramCodegen};
use axle_diagnostics::Span;
use axle_hir::stdlib_metadata::StdlibMetadata;
use axle_hir::{ArenaId, ArraySize, HirProgram, HirType};
use inkwell::context::Context;

/// Bare `ProgramCodegen` over `hir`, with the builder positioned in a
/// fresh `void()` probe function entry block so the widen / narrow
/// helpers can emit instructions.
fn cg_in_probe<'ctx, 'hir>(
    context: &'ctx Context,
    hir: &'hir HirProgram,
) -> ProgramCodegen<'ctx, 'hir> {
    let cg = ProgramCodegen::new_with_opts(
        context,
        "handle_symmetry_test",
        StdlibMetadata::empty(),
        hir,
        CodegenOptions::default(),
    )
    .expect("ProgramCodegen::new_with_opts must succeed");
    let f = cg
        .mcg
        .module
        .add_function("probe", context.void_type().fn_type(&[], false), None);
    let entry = context.append_basic_block(f, "entry");
    cg.ir().position(entry);
    cg
}

/// Widen an undef of `ty`'s LLVM mapping into the i64 handle slot,
/// narrow it back, and assert the narrow side lands on the exact LLVM
/// type the widen side consumed.
fn assert_round_trip<'ctx, 'hir>(cg: &mut ProgramCodegen<'ctx, 'hir>, ty: &HirType) {
    let mapped = cg
        .mcg
        .type_mapper
        .map(ty)
        .unwrap_or_else(|e| panic!("{ty:?} must map to an LLVM type: {e:?}"));
    let input = cg
        .undef_of(mapped)
        .unwrap_or_else(|e| panic!("undef of {ty:?}'s LLVM type must exist: {e:?}"));
    let widened = widen_value_to_i64(cg, Some(input), ty)
        .unwrap_or_else(|e| panic!("widen_value_to_i64 must carry {ty:?}: {e:?}"));
    assert_eq!(
        widened.get_type().get_bit_width(),
        64,
        "the handle ABI is one 64-bit slot — widen({ty:?}) must produce an i64"
    );
    let narrowed = narrow_i64_to_hir_type(cg, widened, ty)
        .unwrap_or_else(|e| panic!("narrow must carry {ty:?} (widen does): {e:?}"));
    assert_eq!(
        narrowed.get_type(),
        mapped,
        "narrow(widen(v : {ty:?})) must land back on the widen side's input LLVM type"
    );
}

/// Every scalar, pointer-shaped, and boxed-composite type the thunk
/// widens must narrow back to the identical LLVM type on the await
/// side — the symmetry contract documented on `widen_value_to_i64`.
#[test]
fn test_widen_narrow_portable_types_round_trip_to_input_llvm_type() {
    let context = Context::create();
    let hir = HirProgram::default();
    let mut cg = cg_in_probe(&context, &hir);

    let portable = [
        HirType::Bool,
        HirType::Char,
        HirType::I8,
        HirType::I16,
        HirType::I32,
        HirType::I64,
        HirType::F32,
        HirType::F64,
        HirType::String,
        HirType::HeapOwned(Box::new(HirType::I32)),
        HirType::HeapShared(Box::new(HirType::I32)),
        HirType::HeapWeak(Box::new(HirType::I32)),
        HirType::Borrow(Box::new(HirType::I32)),
        HirType::ArenaRef(Box::new(HirType::I32), ArenaId::new(0)),
        // Boxed composites: the widen side allocates the result box,
        // the narrow side loads + frees it — the round-trip must still
        // reproduce the composite LLVM type exactly.
        HirType::Tuple(vec![HirType::I32, HirType::I64].into()),
        HirType::Array {
            elem: Box::new(HirType::I32),
            size: ArraySize::Static(4),
        },
    ];
    for ty in &portable {
        assert_round_trip(&mut cg, ty);
    }

    cg.ir().ret(None).expect("terminate probe");
    cg.mcg
        .module
        .verify()
        .expect("the round-trip IR must verify");
}

/// A `void`-returning target occupies the handle slot as the constant
/// `0`, and the await side narrows `Unit` to the canonical unit
/// placeholder.
#[test]
fn test_widen_narrow_void_result_widens_to_zero_and_narrows_to_unit() {
    let context = Context::create();
    let hir = HirProgram::default();
    let mut cg = cg_in_probe(&context, &hir);

    let widened = widen_value_to_i64(&mut cg, None, &HirType::Unit)
        .expect("a void-returning target must widen");
    assert_eq!(
        widened.get_zero_extended_constant(),
        Some(0),
        "a void result must occupy the handle slot as the constant 0"
    );
    let narrowed = narrow_i64_to_hir_type(&mut cg, widened, &HirType::Unit)
        .expect("Unit must narrow (widen carries it)");
    assert_eq!(
        narrowed,
        cg.unit_placeholder(),
        "Unit must narrow back to the canonical unit placeholder value"
    );

    cg.ir().ret(None).expect("terminate probe");
    cg.mcg
        .module
        .verify()
        .expect("the unit round-trip IR must verify");
}

/// A stdlib handle class IS the i64 registry handle at the LLVM level:
/// both sides must pass it through raw, with no conversion.
#[test]
fn test_widen_narrow_stdlib_handle_class_passes_raw_i64_through() {
    let mut hir = HirProgram::new();
    let id = hir.add_type(axle_hir::HirTypeDef::Class {
        name: "Socket".into(),
        base: None,
        traits: vec![],
        fields: vec![],
        methods: vec![],
        type_params: vec![],
        type_args: vec![],
        template_id: None,
        span: Span::dummy(),
        facts: Default::default(),
    });
    hir.add_stdlib_handle_class(id);

    let context = Context::create();
    let mut cg = cg_in_probe(&context, &hir);
    assert_round_trip(&mut cg, &HirType::User(id));

    cg.ir().ret(None).expect("terminate probe");
    cg.mcg
        .module
        .verify()
        .expect("the handle-class round-trip IR must verify — pass-through emits no cast");
}

/// A `HirType` the handle ABI cannot carry must be rejected by BOTH
/// sides — a one-sided rejection is exactly the asymmetric drift the
/// symmetry contract forbids. Sema's async return-type gate rejects
/// these upstream; the pair's catch-all arms are the codegen backstop.
#[test]
fn test_widen_narrow_unportable_types_are_rejected_by_both_sides() {
    let context = Context::create();
    let hir = HirProgram::default();
    let mut cg = cg_in_probe(&context, &hir);

    let unportable = [HirType::Ptr(None), HirType::Range(Box::new(HirType::I64))];
    for ty in &unportable {
        let mapped = cg
            .mcg
            .type_mapper
            .map(ty)
            .unwrap_or_else(|e| panic!("{ty:?} must map to an LLVM type: {e:?}"));
        let input = cg
            .undef_of(mapped)
            .unwrap_or_else(|e| panic!("undef of {ty:?}'s LLVM type must exist: {e:?}"));
        assert!(
            widen_value_to_i64(&mut cg, Some(input), ty).is_err(),
            "widen must reject the non-portable {ty:?}"
        );
        let raw = context.i64_type().get_undef();
        assert!(
            narrow_i64_to_hir_type(&mut cg, raw, ty).is_err(),
            "narrow must reject the non-portable {ty:?} (widen does)"
        );
    }

    cg.ir().ret(None).expect("terminate probe");
    cg.mcg
        .module
        .verify()
        .expect("the rejection paths must emit no IR that breaks the module verifier");
}
