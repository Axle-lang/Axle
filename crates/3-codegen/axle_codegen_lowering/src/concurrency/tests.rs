//! Symmetry tests for the i64 handle round-trip:
//! `thunk::widen_value_to_i64` (spawn side) and
//! `await_op::narrow_i64_to_hir_type` (await side) must handle exactly
//! the same set of `HirType`s — every type one carries the other must
//! too, and the narrow of a widen must land back on the exact LLVM
//! type the widen consumed. Each test drives the pair directly on a
//! bare `ProgramCodegen` probe function and proves the emitted IR
//! with `module.verify()`.

use axle_common::abi::symbol;
use axle_common::IntBits;
use axle_diagnostics::Span;
use axle_hir_core::ids::{ArenaId, HirNodeId, ParamId};
use axle_hir_core::ty::{ArraySize, HirType};
use axle_hir_core::verdict::{AbandonedBlockRelease, ErrorMask, HirAllocStrategy};

use axle_hir::expr::{HirAllocation, HirExpr, HirExprKind, HirJoinCreate, HirSpawn, UnwindEdge};
use axle_hir::program::{HirFunction, HirParameter, HirProgram, HirTypeDef};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir_exports::StdlibMetadata;

use axle_codegen_llvm_kernel::calls::FnParams;
use axle_codegen_llvm_kernel::ir::Context;
use axle_codegen_llvm_kernel::widths::Abi64Encoding;

use super::abi64_map::abi64_encoding_of;
use super::await_op::narrow_i64_to_hir_type;
use super::join::create::join_create;
use super::launch::thunk::widen_value_to_i64;
use crate::{compile_hir_to_module, labels, CodegenOptions, ProgramCodegen};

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
    let f = cg.mcg.module.declare_function(
        "probe",
        FnParams::new().fn_type_void(context.types()),
        None,
    );
    let entry = cg.ir().append_in(f, "entry");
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
        widened.bits(),
        64,
        "the handle ABI is one 64-bit slot — widen({ty:?}) must produce an i64"
    );
    let narrowed = narrow_i64_to_hir_type(cg, widened, ty)
        .unwrap_or_else(|e| panic!("narrow must carry {ty:?} (widen does): {e:?}"));
    assert_eq!(
        narrowed.repr(),
        mapped,
        "narrow(widen(v : {ty:?})) must land back on the widen side's input LLVM type"
    );
}

/// Every scalar, pointer-shaped, and boxed-composite type the thunk
/// widens must narrow back to the identical LLVM type on the await
/// side — the symmetry contract documented on `widen_value_to_i64`.
#[test]
fn test_widen_narrow_portable_types_round_trip_to_input_llvm_type() {
    let context = Context::new();
    let hir = HirProgram::default();
    let mut cg = cg_in_probe(&context, &hir);

    let portable = [
        HirType::Bool,
        HirType::Char,
        HirType::I8,
        HirType::I16,
        HirType::I32,
        HirType::I64,
        HirType::U8,
        HirType::U16,
        HirType::U32,
        HirType::U64,
        HirType::F32,
        HirType::F64,
        HirType::String,
        HirType::Ptr(None),
        HirType::HeapOwned(Box::new(HirType::I32)),
        HirType::HeapShared(Box::new(HirType::I32)),
        HirType::HeapWeak(Box::new(HirType::I32)),
        HirType::Borrow(Box::new(HirType::I32)),
        HirType::ArenaRef(Box::new(HirType::I32), ArenaId::new(0)),
        HirType::Array {
            elem: Box::new(HirType::I32),
            size: ArraySize::Dynamic,
        },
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
    let context = Context::new();
    let hir = HirProgram::default();
    let mut cg = cg_in_probe(&context, &hir);

    let widened = widen_value_to_i64(&mut cg, None, &HirType::Unit)
        .expect("a void-returning target must widen");
    assert_eq!(
        widened.zero_extended(),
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
    let id = hir.add_type(HirTypeDef::Class {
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

    let context = Context::new();
    let mut cg = cg_in_probe(&context, &hir);
    assert_round_trip(&mut cg, &HirType::User(id));

    cg.ir().ret(None).expect("terminate probe");
    cg.mcg
        .module
        .verify()
        .expect("the handle-class round-trip IR must verify — pass-through emits no cast");
}

/// A handle class **wrapped in an ownership tier** is still the raw `i64`: an
/// answer of `Pointer` would hand `ptrtoint` a value already an integer.
#[test]
fn test_widen_narrow_tier_wrapped_handle_class_passes_raw_i64_through() {
    let mut hir = HirProgram::new();
    let id = hir.add_type(HirTypeDef::Class {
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

    let context = Context::new();
    let mut cg = cg_in_probe(&context, &hir);
    for ty in [
        HirType::HeapOwned(Box::new(HirType::User(id))),
        HirType::HeapShared(Box::new(HirType::User(id))),
        HirType::Borrow(Box::new(HirType::User(id))),
        HirType::ArenaRef(Box::new(HirType::User(id)), ArenaId::new(0)),
    ] {
        assert_round_trip(&mut cg, &ty);
    }

    cg.ir().ret(None).expect("terminate probe");
    cg.mcg
        .module
        .verify()
        .expect("the wrapped-handle round-trip IR must verify — pass-through emits no cast");
}

/// A `HirType` the handle ABI cannot carry must be rejected by BOTH
/// sides — a one-sided rejection is exactly the asymmetric drift the
/// symmetry contract forbids. Sema's launch return-type gate rejects
/// these upstream; the projection answering `None` is the codegen backstop.
#[test]
fn test_widen_narrow_unportable_types_are_rejected_by_both_sides() {
    let context = Context::new();
    let hir = HirProgram::default();
    let mut cg = cg_in_probe(&context, &hir);

    let unportable = [HirType::Range(Box::new(HirType::I64))];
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
        let raw = context.types().int(IntBits::B64).const_zero();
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

/// The join-resume function is built under a state of its own: an arena cursor
/// slot belonging to the frame that holds the join must neither be read
/// from inside the resume function (a cross-function reference the verifier
/// refuses) nor lost once the join is lowered.
#[test]
fn test_join_create_with_boxed_element_leaves_the_frames_arena_slot_to_it() {
    let context = Context::new();
    let hir = HirProgram::default();
    let mut cg = cg_in_probe(&context, &hir);
    let slot = cg
        .ir()
        .slot_in_entry(
            context.types().int(IntBits::B64),
            labels::LL_ARENA_CURSOR_SLOT,
        )
        .expect("the probe frame takes an arena cursor slot");
    cg.state.bindings.arena_cursor_slot = Some(slot);

    let futures = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::Ptr(None),
        HirExprKind::NullLiteral,
    );
    let boxed_element = HirType::Array {
        elem: Box::new(HirType::I32),
        size: ArraySize::Static(4),
    };
    join_create(
        &mut cg,
        &HirJoinCreate::new(Box::new(futures), boxed_element),
    )
    .expect("a join over a boxed element must lower");

    assert!(
        cg.state.bindings.arena_cursor_slot.is_some(),
        "the launching frame's arena cursor slot must survive the join's lowering"
    );
    cg.ir().ret(None).expect("terminate probe");
    cg.mcg
        .module
        .verify()
        .expect("the resume function must not name the launching frame's slot");
}

/// The classification table itself, not the round trip over it.
///
/// The round-trip tests above drive both directions and would pass on a table
/// that mapped a type to the *wrong* encoding, as long as it did so
/// consistently — which is exactly what a single shared projection makes easy
/// to do. This pins the rows: what rides the slot as bits, what rides it
/// extended, and which extension.
#[test]
fn test_abi64_encoding_of_classifies_each_portable_type() {
    let context = Context::new();
    let hir = HirProgram::default();
    let cg = cg_in_probe(&context, &hir);

    for (ty, expected) in [
        (HirType::Unit, Abi64Encoding::Unit),
        // Never negative: a `bool` is one bit, a `char` a Unicode scalar.
        // Sign-extending either would carry a set high bit into the slot.
        (HirType::Bool, Abi64Encoding::UnsignedInt { bits: 1 }),
        (HirType::Char, Abi64Encoding::UnsignedInt { bits: 32 }),
        (HirType::I8, Abi64Encoding::SignedInt { bits: 8 }),
        (HirType::I16, Abi64Encoding::SignedInt { bits: 16 }),
        (HirType::I32, Abi64Encoding::SignedInt { bits: 32 }),
        (HirType::I64, Abi64Encoding::SignedInt { bits: 64 }),
        (HirType::U8, Abi64Encoding::UnsignedInt { bits: 8 }),
        (HirType::U16, Abi64Encoding::UnsignedInt { bits: 16 }),
        (HirType::U32, Abi64Encoding::UnsignedInt { bits: 32 }),
        (HirType::U64, Abi64Encoding::UnsignedInt { bits: 64 }),
        (HirType::F32, Abi64Encoding::FloatBits { bits: 32 }),
        (HirType::F64, Abi64Encoding::FloatBits { bits: 64 }),
        (HirType::String, Abi64Encoding::Pointer),
        (HirType::Ptr(None), Abi64Encoding::Pointer),
        (
            HirType::HeapOwned(Box::new(HirType::I32)),
            Abi64Encoding::Pointer,
        ),
        (
            HirType::Array {
                elem: Box::new(HirType::I32),
                size: ArraySize::Dynamic,
            },
            Abi64Encoding::Pointer,
        ),
        (
            HirType::Tuple(vec![HirType::I32, HirType::I64].into()),
            Abi64Encoding::Boxed,
        ),
        (
            HirType::Array {
                elem: Box::new(HirType::I32),
                size: ArraySize::Static(4),
            },
            Abi64Encoding::Boxed,
        ),
    ] {
        assert_eq!(
            abi64_encoding_of(&cg, &ty),
            Some(expected),
            "{ty:?} must ride the slot as {expected:?}"
        );
    }
}

/// The other half of the table: a type the slot cannot carry answers `None`,
/// and both directions turn that into a typed internal error rather than
/// emitting a conversion. Sema's E0729 refuses these upstream, so reaching one
/// is a drift — which is only reportable if the projection admits it does not
/// know the type.
#[test]
fn test_abi64_encoding_of_refuses_what_the_slot_cannot_carry() {
    let context = Context::new();
    let hir = HirProgram::default();
    let cg = cg_in_probe(&context, &hir);

    for ty in [
        HirType::Vec {
            elem: Box::new(HirType::F32),
            lanes: 4,
        },
        HirType::Nullable(Box::new(HirType::I32)),
        HirType::Error,
    ] {
        assert_eq!(
            abi64_encoding_of(&cg, &ty),
            None,
            "{ty:?} has no encoding and must be refused, not converted"
        );
    }
}

/// What sema stamped on a spawned `new` and the constructor it runs.
#[derive(Clone, Copy)]
enum SpawnedConstructor {
    /// Its mask lets nothing out.
    CannotRaise,
    /// Raises, and the site's edge releases the block (`HeapFree`).
    RaisesAllocationOwned,
    /// Raises after parking `self`: the site's edge withholds the release.
    RaisesLeavingTheBlock,
}

impl SpawnedConstructor {
    /// The release the site's unwind edge carries for this constructor.
    fn edge_release(self) -> AbandonedBlockRelease {
        match self {
            SpawnedConstructor::CannotRaise | SpawnedConstructor::RaisesLeavingTheBlock => {
                AbandonedBlockRelease::Withheld
            }
            SpawnedConstructor::RaisesAllocationOwned => AbandonedBlockRelease::HeapFree,
        }
    }

    /// Whether the constructor can raise at all.
    fn raises(self) -> bool {
        match self {
            SpawnedConstructor::CannotRaise => false,
            SpawnedConstructor::RaisesAllocationOwned
            | SpawnedConstructor::RaisesLeavingTheBlock => true,
        }
    }
}

/// A `main` that runs `spawn new Cell()`, whose constructor carries `stamp`,
/// compiled to IR text.
fn compile_spawned_constructor(stamp: SpawnedConstructor) -> String {
    let mut hir = HirProgram::new();
    hir.push_type(cell_class("Dummy"));
    let cell = hir.push_type(cell_class("Cell"));
    let constructor = hir.push_function(HirFunction {
        name: "Cell::ctor".into(),
        params: vec![HirParameter {
            id: ParamId::new(0),
            name: "self".into(),
            ty: HirType::Ptr(None),
            ..Default::default()
        }],
        return_type: HirType::Unit,
        body: HirBlock::new(Vec::new(), Span::dummy()),
        span: Span::dummy(),
        ..Default::default()
    });
    let release = stamp.edge_release();
    if stamp.raises() {
        hir.functions[constructor.index()].set_escapes(ErrorMask::unnamed());
    }
    let mut unwind = UnwindEdge::default();
    unwind.set_abandoned_block_release(release);
    let object = HirType::HeapOwned(Box::new(HirType::User(cell)));
    let allocation = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        object,
        HirExprKind::HeapAlloc(HirAllocation {
            ctor: Default::default(),
            ctor_fid: Some(constructor),
            ty: cell,
            args: Vec::new(),
            strategy: HirAllocStrategy::default(),
            unwind,
            escape: Default::default(),
        }),
    );
    let launch = HirExpr::new(
        HirNodeId::new(1),
        Span::dummy(),
        HirType::I64,
        HirExprKind::Spawn(HirSpawn::task(Box::new(allocation))),
    );
    hir.push_function(HirFunction {
        name: "launcher".into(),
        return_type: HirType::Unit,
        body: HirBlock::new(
            vec![
                HirStmt::new(HirStmtKind::Expression(launch), Span::dummy()),
                HirStmt::new(HirStmtKind::Return(None), Span::dummy()),
            ],
            Span::dummy(),
        ),
        span: Span::dummy(),
        ..Default::default()
    });
    let context = Context::new();
    let module = compile_hir_to_module(&hir, &context, "spawned_ctor")
        .expect("a spawned constructor must compile");
    module
        .verify()
        .expect("the launch and its thunk must verify");
    module.ir_text()
}

fn cell_class(name: &str) -> HirTypeDef {
    HirTypeDef::Class {
        name: name.into(),
        base: None,
        traits: Vec::new(),
        fields: Vec::new(),
        methods: Vec::new(),
        type_params: Vec::new(),
        type_args: Vec::new(),
        template_id: None,
        span: Span::dummy(),
        facts: Default::default(),
    }
}

/// The object a raising constructor leaves behind is freed in the thunk, behind
/// the exception poll: nothing else holds it, so the consumer's poll drops the
/// handle unread.
#[test]
fn test_spawned_constructor_that_raises_frees_its_object_on_the_raised_edge() {
    let ir = compile_spawned_constructor(SpawnedConstructor::RaisesAllocationOwned);
    let release = ir.find(labels::LL_THUNK_CTOR_FAILED_BB).unwrap_or_else(|| {
        panic!(
            "the object must be released on the raised edge:
{ir}"
        )
    });
    assert!(
        ir.contains(&format!("label %{}", labels::LL_THUNK_CTOR_FAILED_BB)),
        "the release is entered by a branch on the poll:
{ir}"
    );
    let work = &ir[release..];
    assert!(
        work.contains(&format!("call void @{}(ptr", symbol::FREE)),
        "the raised edge frees the object:
{ir}"
    );
}

/// The control: a constructor that cannot raise keeps the thunk free of the
/// poll and the release.
#[test]
fn test_spawned_constructor_that_cannot_raise_emits_no_release_edge() {
    let ir = compile_spawned_constructor(SpawnedConstructor::CannotRaise);
    assert!(
        !ir.contains(labels::LL_THUNK_CTOR_FAILED_BB),
        "no raise is possible, so no release edge may be emitted:
{ir}"
    );
}

/// A constructor that parked `self` and then raised leaves the block to leak: the
/// thunk emits no release edge, the verdict the plain `new` path reads.
#[test]
fn test_spawned_constructor_that_parked_self_emits_no_release_edge() {
    let ir = compile_spawned_constructor(SpawnedConstructor::RaisesLeavingTheBlock);
    assert!(
        !ir.contains(labels::LL_THUNK_CTOR_FAILED_BB),
        "the block is reachable from elsewhere, so it must not be freed:
{ir}"
    );
}
