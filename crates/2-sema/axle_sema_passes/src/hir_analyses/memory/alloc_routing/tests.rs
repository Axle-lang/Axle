//! Unit tests for the alloc-routing classifier. These fixtures pin
//! the routing decision for each shape so a refactor that changes
//! the mapping is caught.

use axle_common::limits::STACK_ALLOC_BYTES_MAX;
use axle_common::DataInit;
use axle_diagnostics::Span;
use axle_hir_core::ids::{HirNodeId, LocalId};
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{ArrayCountCheck, FillElision, FrameConfinement, HirAllocStrategy};

use axle_hir::expr::{HirExpr, HirExprKind, HirNewArray};

use super::release_plan::array_repeat_freed_when_uninit;
use super::strategy::{decide_array_repeat, decide_new_array, ArrayHolder};

fn lit_int(v: i128, ty: HirType) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        ty,
        HirExprKind::IntLiteral(v),
    )
}

fn lit_bool(v: bool) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::Bool,
        HirExprKind::BoolLiteral(v),
    )
}

#[test]
fn small_zero_fill_routes_stack_alloca() {
    let value = lit_int(0, HirType::I32);
    let count = lit_int(8, HirType::I64);
    assert_eq!(
        decide_array_repeat(&value, &count, FillElision::Written, false),
        HirAllocStrategy::StackAlloca
    );
}

#[test]
fn small_byte_replicable_nonzero_routes_stack_alloca() {
    // i32[4](-1) → bytes 0xFF.0xFF.0xFF.0xFF → byte-replicable.
    let value = lit_int(-1, HirType::I32);
    let count = lit_int(4, HirType::I64);
    assert_eq!(
        decide_array_repeat(&value, &count, FillElision::Written, false),
        HirAllocStrategy::StackAlloca
    );
}

#[test]
fn non_replicable_small_zero_count_routes_libc_malloc_for_oversize() {
    // i32[N](0x12345678) → bytes differ, not replicable. Even though
    // total fits stack, codegen falls through to malloc + loop fill.
    let value = lit_int(0x12345678, HirType::I32);
    let count = lit_int(4, HirType::I64);
    assert_eq!(
        decide_array_repeat(&value, &count, FillElision::Written, false),
        HirAllocStrategy::LibcUnzeroed
    );
}

#[test]
fn zero_fill_above_stack_threshold_routes_libc_calloc() {
    // i32[20_000] zero-fill: 80_000 bytes > 32 KiB stack threshold,
    // well below huge-page threshold (2 MiB) → libc calloc.
    let value = lit_int(0, HirType::I32);
    let count = lit_int(20_000, HirType::I64);
    const _: () = assert!(20_000_u64 * 4 > STACK_ALLOC_BYTES_MAX);
    assert_eq!(
        decide_array_repeat(&value, &count, FillElision::Written, false),
        HirAllocStrategy::LibcZeroed
    );
}

#[test]
fn zero_fill_above_huge_threshold_routes_huge_calloc() {
    // f64[300_000] zero-fill: 2_400_000 bytes ≥ 2 MiB huge-page
    // threshold.
    let value = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::F64,
        HirExprKind::FloatLiteral(0.0),
    );
    let count = lit_int(300_000, HirType::I64);
    assert_eq!(
        decide_array_repeat(&value, &count, FillElision::Written, false),
        HirAllocStrategy::HugeZeroed
    );
}

#[test]
fn elided_fill_skips_calloc_tier() {
    let value = lit_int(0, HirType::I32);
    let count = lit_int(20_000, HirType::I64);
    // Same payload as the calloc test but `fill_elision = Elided` so
    // sema certified the zero-fill is wasted — drop to plain
    // malloc.
    assert_eq!(
        decide_array_repeat(&value, &count, FillElision::Elided, false),
        HirAllocStrategy::LibcUnzeroed
    );
}

// --- The safety invariant `unzeroed_alloc` relies on: it may only flip `fill_elision`
// when the post-flip buffer is still on a freed heap tier. A buffer staying on
// `StackAlloca` registered no scope-exit free, so flipping it would make codegen
// `malloc` a buffer nobody frees — a leak. Pinned by `array_repeat_freed_when_uninit`.

#[test]
fn test_freed_when_uninit_stack_tier_buffer_returns_false() {
    // i32[1000] = 4000 bytes: > 512 (so it is an ArrayRepeat, not an
    // inline ArrayInit) and ≤ 32 KiB → StackAlloca at fill_elision=Written.
    // The fill must NOT be dropped: there is no scope-exit free for it.
    let value = lit_int(0, HirType::I32);
    let count = lit_int(1000, HirType::I64);
    const _: () = assert!(1000_u64 * 4 <= STACK_ALLOC_BYTES_MAX);
    assert_eq!(
        decide_array_repeat(&value, &count, FillElision::Written, false),
        HirAllocStrategy::StackAlloca
    );
    assert!(
        !array_repeat_freed_when_uninit(&value, &count),
        "a stack-tier buffer is not freed, so its zero-fill must be retained"
    );
}

#[test]
fn test_freed_when_uninit_heap_tier_buffer_returns_true() {
    // i32[20_000] = 80_000 bytes > 32 KiB → libc tier. Dropping the
    // fill is sound: drop_insertion registers a FreeArray/DropArray.
    let value = lit_int(0, HirType::I32);
    let count = lit_int(20_000, HirType::I64);
    const _: () = assert!(20_000_u64 * 4 > STACK_ALLOC_BYTES_MAX);
    assert!(
        array_repeat_freed_when_uninit(&value, &count),
        "a libc-tier buffer is freed, so the zero-fill may be dropped"
    );
}

#[test]
fn dynamic_count_routes_libc_malloc() {
    let value = lit_int(0, HirType::I32);
    // Dynamic count: a Local read (non-literal) → no constant.
    let count = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I64,
        HirExprKind::Local(LocalId::new(0)),
    );
    assert_eq!(
        decide_array_repeat(&value, &count, FillElision::Written, false),
        HirAllocStrategy::LibcUnzeroed
    );
}

#[test]
fn bool_zero_fill_small_routes_stack_alloca() {
    // bool[16](false) → 16 bytes (Bool widens to i8) → stack alloca.
    let value = lit_bool(false);
    let count = lit_int(16, HirType::I64);
    assert_eq!(
        decide_array_repeat(&value, &count, FillElision::Written, false),
        HirAllocStrategy::StackAlloca
    );
}

#[test]
fn new_array_positive_literal_skips_runtime_check() {
    let m = HirNewArray {
        elem: HirType::I32,
        count: Box::new(lit_int(16, HirType::I32)),
        strategy: HirAllocStrategy::default(),
        count_proof: Box::default(),
        data_init: DataInit::default(),
        supersedes: None,
        confinement: Default::default(),
    };
    let (_, check) = decide_new_array(&m, ArrayHolder::Owned);
    assert_eq!(check, ArrayCountCheck::None);
}

#[test]
fn new_array_dynamic_count_keeps_runtime_check() {
    let m = HirNewArray {
        elem: HirType::I32,
        count: Box::new(HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Local(LocalId::new(0)),
        )),
        strategy: HirAllocStrategy::default(),
        count_proof: Box::default(),
        data_init: DataInit::default(),
        supersedes: None,
        confinement: Default::default(),
    };
    let (_, check) = decide_new_array(&m, ArrayHolder::Owned);
    assert_eq!(check, ArrayCountCheck::RequireNonNegative);
}

#[test]
fn new_array_huge_total_routes_huge_alloc() {
    // i32[800_000] → 3_200_000 bytes ≥ 2 MiB.
    let m = HirNewArray {
        elem: HirType::I32,
        count: Box::new(lit_int(800_000, HirType::I32)),
        strategy: HirAllocStrategy::default(),
        count_proof: Box::default(),
        data_init: DataInit::Unzeroed,
        supersedes: None,
        confinement: Default::default(),
    };
    let (strat, _) = decide_new_array(&m, ArrayHolder::Owned);
    assert_eq!(strat, HirAllocStrategy::HugeUnzeroed);
}

/// A zeroed buffer on the huge tier takes the calloc flavour: the kernel's fresh
/// pages are the zeros, so no clearing pass follows the allocation.
#[test]
fn test_decide_new_array_huge_zeroed_total_routes_huge_calloc() {
    let m = HirNewArray {
        elem: HirType::I32,
        count: Box::new(lit_int(800_000, HirType::I32)),
        strategy: HirAllocStrategy::default(),
        count_proof: Box::default(),
        data_init: DataInit::Zeroed,
        supersedes: None,
        confinement: Default::default(),
    };
    let (strat, _) = decide_new_array(&m, ArrayHolder::Owned);
    assert_eq!(strat, HirAllocStrategy::HugeZeroed);
}

fn confined_new_array(elem: HirType, count: HirExpr) -> HirNewArray {
    HirNewArray {
        elem,
        count: Box::new(count),
        strategy: HirAllocStrategy::default(),
        count_proof: Box::default(),
        data_init: DataInit::default(),
        supersedes: None,
        confinement: FrameConfinement::Confined,
    }
}

#[test]
fn new_array_confined_small_constant_routes_stack_alloca() {
    let m = confined_new_array(HirType::I64, lit_int(16, HirType::I64));
    let (strat, check) = decide_new_array(&m, ArrayHolder::Owned);
    assert_eq!(strat, HirAllocStrategy::StackAlloca);
    assert_eq!(check, ArrayCountCheck::None);
}

#[test]
fn test_new_array_confined_past_the_stack_cap_routes_arena_bump() {
    // One element over the cap once the header is counted: the frame slot
    // declines it, and the confined buffer goes to the frame's arena instead.
    let count = lit_int(i128::from(STACK_ALLOC_BYTES_MAX / 8), HirType::I64);
    let m = confined_new_array(HirType::I64, count);
    let (strat, check) = decide_new_array(&m, ArrayHolder::Owned);
    assert_eq!(strat, HirAllocStrategy::ArenaBump);
    assert_eq!(check, ArrayCountCheck::None);
}

fn dynamic_count() -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I64,
        HirExprKind::Local(LocalId::new(0)),
    )
}

#[test]
fn test_new_array_confined_dynamic_count_routes_arena_bump_with_its_guard() {
    let m = confined_new_array(HirType::I64, dynamic_count());
    let (strat, check) = decide_new_array(&m, ArrayHolder::Owned);
    assert_eq!(strat, HirAllocStrategy::ArenaBump);
    assert_eq!(check, ArrayCountCheck::RequireNonNegative);
}

/// The control of the arena rung: the same shape, unconfined, stays libc.
#[test]
fn test_new_array_escaping_dynamic_count_routes_libc_calloc() {
    let mut m = confined_new_array(HirType::I64, dynamic_count());
    m.set_confinement(FrameConfinement::Escapes);
    let (strat, _) = decide_new_array(&m, ArrayHolder::Owned);
    assert_eq!(strat, HirAllocStrategy::LibcZeroed);
}

#[test]
fn new_array_confined_owning_element_routes_libc_calloc() {
    let m = confined_new_array(HirType::String, lit_int(16, HirType::I64));
    let (strat, _) = decide_new_array(&m, ArrayHolder::Owned);
    assert_eq!(strat, HirAllocStrategy::LibcZeroed);
    let dynamic = confined_new_array(HirType::String, dynamic_count());
    let (strat, _) = decide_new_array(&dynamic, ArrayHolder::Owned);
    assert_eq!(strat, HirAllocStrategy::LibcZeroed);
}

// --- Router-level tests: the `HirVisitMut` that *stamps* the strategy
// onto each allocation node (vs. the pure classifiers above). These
// pin that `AllocRouter::visit_expr` writes the right strategy per
// variant and materialise the exhaustiveness invariant of the router.

mod router {

    use axle_common::DataInit;
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{ArenaId, HirNodeId, TypeId};
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::{FillElision, HirAllocStrategy};

    use axle_hir::expr::{HirAllocation, HirArenaAllocation, HirExpr, HirExprKind};
    use axle_hir::visitor::HirVisitMut;

    use super::super::router::AllocRouter;

    fn alloc_payload() -> HirAllocation {
        HirAllocation {
            escape: Default::default(),
            ctor: Default::default(),
            ctor_fid: None,
            ty: TypeId::new(1),
            args: vec![],
            strategy: HirAllocStrategy::default(),
            unwind: Default::default(),
        }
    }

    fn route(kind: HirExprKind) -> HirExpr {
        let mut e = HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I64, kind);
        let mut router = AllocRouter;
        router.visit_expr(&mut e);
        e
    }

    #[test]
    fn test_router_heap_alloc_stamps_libc_malloc() {
        let e = route(HirExprKind::HeapAlloc(alloc_payload()));
        match e.kind {
            HirExprKind::HeapAlloc(a) => assert_eq!(a.strategy, HirAllocStrategy::LibcUnzeroed),
            _ => panic!("expected HeapAlloc"),
        }
    }

    #[test]
    fn test_router_stack_alloc_stamps_libc_malloc() {
        let e = route(HirExprKind::StackAlloc(alloc_payload()));
        match e.kind {
            HirExprKind::StackAlloc(a) => assert_eq!(a.strategy, HirAllocStrategy::LibcUnzeroed),
            _ => panic!("expected StackAlloc"),
        }
    }

    #[test]
    fn test_router_shared_alloc_stamps_shared_alloc() {
        let e = route(HirExprKind::SharedAlloc(alloc_payload()));
        match e.kind {
            HirExprKind::SharedAlloc(a) => assert_eq!(a.strategy, HirAllocStrategy::SharedAlloc),
            _ => panic!("expected SharedAlloc"),
        }
    }

    #[test]
    fn test_router_arena_alloc_stamps_arena_bump() {
        let e = route(HirExprKind::ArenaAlloc(HirArenaAllocation {
            ty: TypeId::new(1),
            args: vec![],
            arena: ArenaId::new(0),
            strategy: HirAllocStrategy::default(),
            unwind: Default::default(),
            finalizer: None,
            ctor_fid: None,
            ctor: Default::default(),
        }));
        match e.kind {
            HirExprKind::ArenaAlloc(a) => assert_eq!(a.strategy, HirAllocStrategy::ArenaBump),
            _ => panic!("expected ArenaAlloc"),
        }
    }

    #[test]
    fn test_router_non_alloc_node_leaves_no_strategy() {
        // A non-allocation node must pass through untouched (the
        // exhaustive non-alloc arm is a no-op).
        let e = route(HirExprKind::IntLiteral(7));
        assert!(matches!(e.kind, HirExprKind::IntLiteral(7)));
    }

    fn int_lit(v: i128, ty: HirType) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            ty,
            HirExprKind::IntLiteral(v),
        )
    }

    #[test]
    fn test_router_confined_new_array_stamps_stack_alloca() {
        // The verdict the escape stamp wrote is the only input the router adds to
        // the shape; the tier and the guard both land on the node.
        let confined = super::confined_new_array(HirType::I64, int_lit(16, HirType::I64));
        let e = route(HirExprKind::NewArray(confined));
        let HirExprKind::NewArray(m) = e.kind else {
            panic!("expected NewArray");
        };
        assert_eq!(m.strategy, HirAllocStrategy::StackAlloca);
        assert_eq!(
            m.count_proof.check,
            axle_hir_core::verdict::ArrayCountCheck::None
        );
        assert_eq!(
            m.data_init,
            DataInit::Zeroed,
            "routing never relaxes the clearing of a buffer: only `unzeroed_alloc` does"
        );
    }

    /// The arena rung lands on the node with the zeroing the builder promised:
    /// arena memory is not zeroed, so `Zeroed` is what tells codegen to clear it.
    #[test]
    fn test_router_confined_dynamic_new_array_stamps_arena_bump() {
        let confined = super::confined_new_array(HirType::I64, super::dynamic_count());
        let e = route(HirExprKind::NewArray(confined));
        let HirExprKind::NewArray(m) = e.kind else {
            panic!("expected NewArray");
        };
        assert_eq!(m.strategy, HirAllocStrategy::ArenaBump);
        assert_eq!(
            m.count_proof.check,
            axle_hir_core::verdict::ArrayCountCheck::RequireNonNegative
        );
        assert_eq!(m.data_init, DataInit::Zeroed);
    }

    fn array_repeat(value: HirExpr, count: HirExpr) -> HirExprKind {
        HirExprKind::ArrayRepeat {
            value: Box::new(value),
            count: Box::new(count),
            fill_elision: FillElision::Written,
            strategy: HirAllocStrategy::default(),
            fill_byte: None,
            headered: false,
            count_proof: Default::default(),
            data_init: Default::default(),
        }
    }

    #[test]
    fn test_router_array_repeat_stamps_replicable_fill_byte() {
        // `i32[8](0x12345678)` — bytes differ → not replicable. Codegen
        // reads `None` and takes the open-coded loop-fill path.
        let e = route(array_repeat(
            int_lit(0x1234_5678, HirType::I32),
            int_lit(8, HirType::I64),
        ));
        let HirExprKind::ArrayRepeat { fill_byte, .. } = e.kind else {
            panic!("expected ArrayRepeat");
        };
        assert_eq!(fill_byte, None, "a non-byte-replicable fill stamps None");
    }

    #[test]
    fn test_router_array_repeat_stamps_zero_fill_byte() {
        // `i32[8](0)` — byte-replicable zero → `Some(0)`, the memset byte
        // codegen reads instead of re-classifying the lowered value.
        let e = route(array_repeat(
            int_lit(0, HirType::I32),
            int_lit(8, HirType::I64),
        ));
        let HirExprKind::ArrayRepeat {
            fill_byte,
            strategy,
            ..
        } = e.kind
        else {
            panic!("expected ArrayRepeat");
        };
        assert_eq!(fill_byte, Some(0), "a zero fill stamps the memset byte 0");
        assert_eq!(strategy, HirAllocStrategy::StackAlloca);
    }

    fn repeat_data_init(kind: HirExprKind) -> DataInit {
        let HirExprKind::ArrayRepeat { data_init, .. } = route(kind).kind else {
            panic!("expected ArrayRepeat");
        };
        data_init
    }

    /// The allocation provides the zero fill itself, so a zero fill is `Zeroed`;
    /// every other fill is written over an unzeroed block.
    #[test]
    fn test_router_array_repeat_stamps_data_init_from_the_fill() {
        let zero = array_repeat(int_lit(0, HirType::I32), int_lit(8, HirType::I64));
        assert_eq!(repeat_data_init(zero), DataInit::Zeroed);
        let nonzero = array_repeat(int_lit(-1, HirType::I32), int_lit(8, HirType::I64));
        assert_eq!(repeat_data_init(nonzero), DataInit::Unzeroed);
        let open_coded = array_repeat(int_lit(0x1234_5678, HirType::I32), int_lit(8, HirType::I64));
        assert_eq!(repeat_data_init(open_coded), DataInit::Unzeroed);
    }

    /// A buffer `unzeroed_alloc` proved fully overwritten is never cleared.
    #[test]
    fn test_router_array_repeat_overwritten_before_read_is_unzeroed() {
        let HirExprKind::ArrayRepeat {
            value,
            count,
            strategy,
            fill_byte,
            headered,
            count_proof,
            data_init,
            ..
        } = array_repeat(int_lit(0, HirType::I32), int_lit(8, HirType::I64))
        else {
            panic!("expected ArrayRepeat");
        };
        let elided = HirExprKind::ArrayRepeat {
            value,
            count,
            fill_elision: FillElision::Elided,
            strategy,
            fill_byte,
            headered,
            count_proof,
            data_init,
        };
        assert_eq!(repeat_data_init(elided), DataInit::Unzeroed);
    }

    #[test]
    fn test_router_array_repeat_stamps_nonzero_replicable_fill_byte() {
        // `i32[4](-1)` — bytes 0xFF×4 → replicable `Some(0xFF)`.
        let e = route(array_repeat(
            int_lit(-1, HirType::I32),
            int_lit(4, HirType::I64),
        ));
        let HirExprKind::ArrayRepeat { fill_byte, .. } = e.kind else {
            panic!("expected ArrayRepeat");
        };
        assert_eq!(
            fill_byte,
            Some(0xFF),
            "0xFFFFFFFF is the byte 0xFF replicated"
        );
    }
}
