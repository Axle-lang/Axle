//! Boundary and consistency tests for the tier a `new T[n]` / `T[N](v)` buffer
//! takes: the thresholds, the shapes they route, the journal line each verdict
//! files, and the scope-exit release that must agree with the same classifiers.

use axle_common::limits::{ARRAY_HEADER_SIZE, HUGE_PAGE_MIN_BYTES, STACK_ALLOC_BYTES_MAX};
use axle_common::DataInit;
use axle_diagnostics::Span;
use axle_hir::expr::{
    FramePlacement, FrameRefusal, HirExpr, HirExprKind, HirNewArray, HirReallocSource,
};
use axle_hir::visitor::HirVisitMut;
use axle_hir_core::ids::{HirNodeId, LocalId, TypeId};
use axle_hir_core::stamp::Reason;
use axle_hir_core::ty::{ArraySize, HirType};
use axle_hir_core::verdict::{
    ArrayCountCheck, CopyBounds, FillElision, FrameConfinement, HirAllocStrategy,
};
use axle_sema_decisions::{recorder, Blocker, Decision, Outcome, Subject};
use axle_sema_facts::ownership::huge_tier;
use axle_sema_facts::ownership::reclaim::is_huge_tier_alloc;

use super::journal::{record_array_repeat, NewArrayAccount};
use super::release_plan::{
    array_buffer_strategy, array_repeat_freed_when_uninit, classify_array_buffer_init,
    reclaimed_with_frame, ArrayBufferDrop,
};
use super::router::AllocRouter;
use super::strategy::{
    byte_replicable_fill_byte, decide_array_repeat, decide_new_array, ArrayHolder,
};

const DOUBLE_WORD_BYTES: u64 = 8;
const WORD_BYTES: u64 = 4;
const BYTE_BYTES: u64 = 1;
const CHAR_BYTES: u64 = 4;
const BOOL_BYTES: u64 = 1;

/// The largest `i64` count a headerless `T[N](v)` keeps in its frame.
const STACK_CAP_I64_REPEAT_ELEMS: i128 = (STACK_ALLOC_BYTES_MAX / DOUBLE_WORD_BYTES) as i128;
/// The first `i64` count whose payload reaches the huge-page floor.
const HUGE_I64_ELEMS: i128 = (HUGE_PAGE_MIN_BYTES / DOUBLE_WORD_BYTES) as i128;
/// The `i64` element count a `new i64[n]` keeps in its frame before the header
/// is taken into account: `(cap - header) / 8`.
const SLOT_I64_ELEMS: i128 =
    ((STACK_ALLOC_BYTES_MAX - ARRAY_HEADER_SIZE) / DOUBLE_WORD_BYTES) as i128;
const SLOT_I8_ELEMS: i128 = (STACK_ALLOC_BYTES_MAX - ARRAY_HEADER_SIZE) as i128;
const SLOT_CHAR_ELEMS: i128 = ((STACK_ALLOC_BYTES_MAX - ARRAY_HEADER_SIZE) / CHAR_BYTES) as i128;
const MINUS_ONE: i128 = -1;
/// `u64::MAX + 6`: one count past what a `u64` can hold, with a low part of five.
const ABOVE_U64: i128 = (u64::MAX as i128) + 6;
const ALL_ONES_FILL_I64: i128 = 0x0101_0101_0101_0101;
const ALL_ONES_FILL_I32: i128 = 0x0101_0101;
const ALL_ONES_BYTE: u8 = 0xFF;
const ONE_BYTE: u8 = 1;

/// A tier answer grouped by who releases the buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TierClass {
    /// Reclaimed by the frame pop or the arena rewind: no release is owed.
    Frame,
    /// A libc buffer, freed by `libc::free` or `calloc`'s pairing.
    Libc,
    /// A buffer on the huge (mmap) tier, freed by the huge release.
    Huge,
    /// A shared handle's block, released by its count.
    Shared,
}

fn class_of(strategy: HirAllocStrategy) -> TierClass {
    match strategy {
        HirAllocStrategy::StackAlloca | HirAllocStrategy::ArenaBump => TierClass::Frame,
        HirAllocStrategy::LibcUnzeroed | HirAllocStrategy::LibcZeroed => TierClass::Libc,
        HirAllocStrategy::HugeUnzeroed | HirAllocStrategy::HugeZeroed => TierClass::Huge,
        HirAllocStrategy::SharedAlloc | HirAllocStrategy::StdlibFfiHandle => TierClass::Shared,
    }
}

fn value(ty: HirType, kind: HirExprKind) -> HirExpr {
    HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, kind)
}

fn int(n: i128, ty: HirType) -> HirExpr {
    value(ty, HirExprKind::IntLiteral(n))
}

/// A count as the program writes it: a literal, or a runtime local when `None`.
fn count_of(n: Option<i128>) -> HirExpr {
    match n {
        Some(literal) => int(literal, HirType::I64),
        None => value(HirType::I64, HirExprKind::Local(LocalId::new(0))),
    }
}

fn grown_source() -> Box<HirReallocSource> {
    Box::new(HirReallocSource {
        old: Box::new(count_of(None)),
        preserved: Box::new(count_of(None)),
        copy_bounds: CopyBounds::Proven,
    })
}

fn buffer(
    elem: HirType,
    count: HirExpr,
    confined: bool,
    data_init: DataInit,
    grown: bool,
) -> HirNewArray {
    HirNewArray {
        elem,
        count: Box::new(count),
        strategy: HirAllocStrategy::default(),
        count_proof: Box::default(),
        data_init,
        supersedes: grown.then(grown_source),
        confinement: match confined {
            true => FrameConfinement::Confined,
            false => FrameConfinement::Escapes,
        },
    }
}

fn holder_type(holder: ArrayHolder) -> HirType {
    match holder {
        ArrayHolder::Owned => HirType::HeapOwned(Box::new(HirType::I64)),
        ArrayHolder::Shared => HirType::HeapShared(Box::new(HirType::I64)),
    }
}

fn new_array_expr(m: HirNewArray, holder: ArrayHolder) -> HirExpr {
    value(holder_type(holder), HirExprKind::NewArray(m))
}

fn route(mut e: HirExpr) -> HirExpr {
    let mut router = AllocRouter;
    router.visit_expr(&mut e);
    e
}

fn repeat_expr(
    fill: HirExpr,
    count: HirExpr,
    fill_elision: FillElision,
    headered: bool,
) -> HirExpr {
    let elem = fill.ty.clone();
    value(
        HirType::HeapOwned(Box::new(elem)),
        HirExprKind::ArrayRepeat {
            value: Box::new(fill),
            count: Box::new(count),
            fill_elision,
            strategy: HirAllocStrategy::default(),
            fill_byte: None,
            headered,
            count_proof: Default::default(),
            data_init: DataInit::default(),
        },
    )
}

struct RoutedRepeat {
    strategy: HirAllocStrategy,
    fill_byte: Option<u8>,
    data_init: DataInit,
}

fn routed_repeat(e: HirExpr) -> RoutedRepeat {
    match route(e).kind {
        HirExprKind::ArrayRepeat {
            strategy,
            fill_byte,
            data_init,
            ..
        } => RoutedRepeat {
            strategy,
            fill_byte,
            data_init,
        },
        other => panic!("an ArrayRepeat routes to an ArrayRepeat, got {other:?}"),
    }
}

/// The journal lines `NewArrayAccount` files for one `new T[n]` verdict.
fn journal_of(
    m: &HirNewArray,
    holder: ArrayHolder,
    strategy: HirAllocStrategy,
    check: ArrayCountCheck,
) -> Vec<Decision> {
    let recording = recorder().expect("a fresh thread is not recording");
    NewArrayAccount::of(m, holder, strategy).record(m, strategy, check);
    recording.take()
}

/// The frame refusal the journal files for a buffer neither placement holds.
fn expected_frame_refusal(m: &HirNewArray) -> Blocker {
    match m.frame_placement() {
        FramePlacement::Slot | FramePlacement::Arena => Blocker::EscapesFrame,
        FramePlacement::Refused(FrameRefusal::ElementsOwnResources) => {
            Blocker::ElementsOwnResources
        }
        FramePlacement::Refused(FrameRefusal::GrownByRealloc) => Blocker::BufferGrownByRealloc,
    }
}

fn grid_elements() -> Vec<HirType> {
    vec![
        HirType::Bool,
        HirType::Char,
        HirType::I8,
        HirType::I16,
        HirType::I32,
        HirType::I64,
        HirType::F32,
        HirType::F64,
        HirType::String,
        HirType::User(TypeId::new(1)),
        HirType::HeapShared(Box::new(HirType::I64)),
        HirType::TypeParam(0),
        HirType::Nullable(Box::new(HirType::I64)),
        HirType::Array {
            elem: Box::new(HirType::I64),
            size: ArraySize::Dynamic,
        },
        HirType::Ptr(None),
        HirType::Unit,
    ]
}

fn new_array_counts() -> Vec<Option<i128>> {
    vec![
        Some(0),
        Some(1),
        Some(MINUS_ONE),
        Some(SLOT_I8_ELEMS),
        Some(SLOT_I8_ELEMS + 1),
        Some(SLOT_I64_ELEMS),
        Some(SLOT_I64_ELEMS + 1),
        Some(HUGE_I64_ELEMS),
        None,
    ]
}

/// A fill literal, as the program writes it.
#[derive(Clone, Copy)]
enum FillLiteral {
    Int(i128),
    Float(f64),
    Bool(bool),
    Char(char),
    Null,
}

fn fill_kind(literal: FillLiteral) -> HirExprKind {
    match literal {
        FillLiteral::Int(n) => HirExprKind::IntLiteral(n),
        FillLiteral::Float(f) => HirExprKind::FloatLiteral(f),
        FillLiteral::Bool(b) => HirExprKind::BoolLiteral(b),
        FillLiteral::Char(c) => HirExprKind::CharLiteral(c),
        FillLiteral::Null => HirExprKind::NullLiteral,
    }
}

/// A fill's element type, its literal, and its element width.
fn grid_fills() -> Vec<(HirType, FillLiteral, u64)> {
    vec![
        (HirType::I64, FillLiteral::Int(0), DOUBLE_WORD_BYTES),
        (HirType::I64, FillLiteral::Int(MINUS_ONE), DOUBLE_WORD_BYTES),
        (
            HirType::I64,
            FillLiteral::Int(ALL_ONES_FILL_I64),
            DOUBLE_WORD_BYTES,
        ),
        (
            HirType::I32,
            FillLiteral::Int(ALL_ONES_FILL_I32),
            WORD_BYTES,
        ),
        (HirType::I32, FillLiteral::Int(1), WORD_BYTES),
        (HirType::I32, FillLiteral::Int(MINUS_ONE), WORD_BYTES),
        (HirType::I8, FillLiteral::Int(0), BYTE_BYTES),
        (HirType::F64, FillLiteral::Float(0.0), DOUBLE_WORD_BYTES),
        (HirType::F64, FillLiteral::Float(-0.0), DOUBLE_WORD_BYTES),
        (HirType::F32, FillLiteral::Float(0.0), WORD_BYTES),
        (HirType::Bool, FillLiteral::Bool(true), BOOL_BYTES),
        (HirType::Bool, FillLiteral::Bool(false), BOOL_BYTES),
        (HirType::Char, FillLiteral::Char('\0'), CHAR_BYTES),
        (HirType::Char, FillLiteral::Char('A'), CHAR_BYTES),
        (HirType::Ptr(None), FillLiteral::Null, DOUBLE_WORD_BYTES),
    ]
}

fn repeat_counts() -> Vec<Option<i128>> {
    vec![
        Some(0),
        Some(1),
        Some(100),
        Some(STACK_CAP_I64_REPEAT_ELEMS - 1),
        Some(STACK_CAP_I64_REPEAT_ELEMS),
        Some(STACK_CAP_I64_REPEAT_ELEMS + 1),
        Some(8192),
        Some(8193),
        Some(HUGE_I64_ELEMS - 1),
        Some(HUGE_I64_ELEMS),
        Some(MINUS_ONE),
        None,
    ]
}

// ── Byte replicability of the fill ──────────────────────────────────────

#[test]
fn test_byte_replicable_fill_byte_zero_int_is_zero() {
    assert_eq!(byte_replicable_fill_byte(&int(0, HirType::I32)), Some(0));
}

#[test]
fn test_byte_replicable_fill_byte_minus_one_i32_is_all_ones_byte() {
    assert_eq!(
        byte_replicable_fill_byte(&int(MINUS_ONE, HirType::I32)),
        Some(ALL_ONES_BYTE)
    );
}

#[test]
fn test_byte_replicable_fill_byte_minus_one_i64_is_all_ones_byte() {
    assert_eq!(
        byte_replicable_fill_byte(&int(MINUS_ONE, HirType::I64)),
        Some(ALL_ONES_BYTE)
    );
}

#[test]
fn test_byte_replicable_fill_byte_u8_max_is_all_ones_byte() {
    assert_eq!(
        byte_replicable_fill_byte(&int(255, HirType::U8)),
        Some(ALL_ONES_BYTE)
    );
}

#[test]
fn test_byte_replicable_fill_byte_repeated_pattern_i32_is_its_byte() {
    assert_eq!(
        byte_replicable_fill_byte(&int(ALL_ONES_FILL_I32, HirType::I32)),
        Some(ONE_BYTE)
    );
}

#[test]
fn test_byte_replicable_fill_byte_single_one_i32_is_not_replicable() {
    assert_eq!(byte_replicable_fill_byte(&int(1, HirType::I32)), None);
}

#[test]
fn test_byte_replicable_fill_byte_two_byte_pattern_i32_is_not_replicable() {
    assert_eq!(byte_replicable_fill_byte(&int(0x0100, HirType::I32)), None);
}

#[test]
fn test_byte_replicable_fill_byte_positive_zero_float_is_zero() {
    let f64_zero = value(HirType::F64, HirExprKind::FloatLiteral(0.0));
    let f32_zero = value(HirType::F32, HirExprKind::FloatLiteral(0.0));
    assert_eq!(byte_replicable_fill_byte(&f64_zero), Some(0));
    assert_eq!(byte_replicable_fill_byte(&f32_zero), Some(0));
}

#[test]
fn test_byte_replicable_fill_byte_negative_zero_float_is_not_replicable() {
    let f64_neg = value(HirType::F64, HirExprKind::FloatLiteral(-0.0));
    let f32_neg = value(HirType::F32, HirExprKind::FloatLiteral(-0.0));
    assert_eq!(byte_replicable_fill_byte(&f64_neg), None);
    assert_eq!(byte_replicable_fill_byte(&f32_neg), None);
}

#[test]
fn test_byte_replicable_fill_byte_nonzero_float_is_not_replicable() {
    let one = value(HirType::F64, HirExprKind::FloatLiteral(1.0));
    assert_eq!(byte_replicable_fill_byte(&one), None);
}

#[test]
fn test_byte_replicable_fill_byte_bool_false_is_zero_and_true_is_one() {
    let t = value(HirType::Bool, HirExprKind::BoolLiteral(true));
    let f = value(HirType::Bool, HirExprKind::BoolLiteral(false));
    assert_eq!(byte_replicable_fill_byte(&t), Some(ONE_BYTE));
    assert_eq!(byte_replicable_fill_byte(&f), Some(0));
}

#[test]
fn test_byte_replicable_fill_byte_char_nul_is_zero_and_letter_is_not() {
    let nul = value(HirType::Char, HirExprKind::CharLiteral('\0'));
    let letter = value(HirType::Char, HirExprKind::CharLiteral('A'));
    assert_eq!(byte_replicable_fill_byte(&nul), Some(0));
    assert_eq!(byte_replicable_fill_byte(&letter), None);
}

#[test]
fn test_byte_replicable_fill_byte_null_literal_is_zero() {
    let null = value(HirType::Ptr(None), HirExprKind::NullLiteral);
    assert_eq!(byte_replicable_fill_byte(&null), Some(0));
}

#[test]
fn test_byte_replicable_fill_byte_non_literal_is_not_replicable() {
    assert_eq!(byte_replicable_fill_byte(&count_of(None)), None);
}

// ── Headerless `T[N](v)` routing ────────────────────────────────────────

#[test]
fn test_decide_array_repeat_total_exactly_stack_cap_zero_fill_is_stack_alloca() {
    let strategy = decide_array_repeat(
        &int(0, HirType::I64),
        &int(STACK_CAP_I64_REPEAT_ELEMS, HirType::I64),
        FillElision::Written,
        false,
    );
    assert_eq!(strategy, HirAllocStrategy::StackAlloca);
}

#[test]
fn test_decide_array_repeat_one_element_past_cap_zero_fill_is_libc_calloc() {
    let strategy = decide_array_repeat(
        &int(0, HirType::I64),
        &int(STACK_CAP_I64_REPEAT_ELEMS + 1, HirType::I64),
        FillElision::Written,
        false,
    );
    assert_eq!(strategy, HirAllocStrategy::LibcZeroed);
}

#[test]
fn test_decide_array_repeat_one_element_past_cap_replicable_fill_is_libc_malloc() {
    let strategy = decide_array_repeat(
        &int(ALL_ONES_FILL_I64, HirType::I64),
        &int(STACK_CAP_I64_REPEAT_ELEMS + 1, HirType::I64),
        FillElision::Written,
        false,
    );
    assert_eq!(strategy, HirAllocStrategy::LibcUnzeroed);
}

#[test]
fn test_decide_array_repeat_exact_cap_replicable_nonzero_fill_is_stack_alloca() {
    let strategy = decide_array_repeat(
        &int(ALL_ONES_FILL_I64, HirType::I64),
        &int(STACK_CAP_I64_REPEAT_ELEMS, HirType::I64),
        FillElision::Written,
        false,
    );
    assert_eq!(strategy, HirAllocStrategy::StackAlloca);
}

#[test]
fn test_decide_array_repeat_non_replicable_small_fill_is_libc_malloc() {
    let strategy = decide_array_repeat(
        &int(1, HirType::I32),
        &int(100, HirType::I64),
        FillElision::Written,
        false,
    );
    assert_eq!(strategy, HirAllocStrategy::LibcUnzeroed);
}

#[test]
fn test_decide_array_repeat_minus_one_i32_fill_is_stack_alloca() {
    let strategy = decide_array_repeat(
        &int(MINUS_ONE, HirType::I32),
        &int(8192, HirType::I64),
        FillElision::Written,
        false,
    );
    assert_eq!(strategy, HirAllocStrategy::StackAlloca);
}

#[test]
fn test_decide_array_repeat_bool_fill_counts_one_byte_per_element() {
    let fill = value(HirType::Bool, HirExprKind::BoolLiteral(true));
    let at_cap = decide_array_repeat(
        &fill,
        &int(i128::from(STACK_ALLOC_BYTES_MAX), HirType::I64),
        FillElision::Written,
        false,
    );
    let past_cap = decide_array_repeat(
        &fill,
        &int(i128::from(STACK_ALLOC_BYTES_MAX) + 1, HirType::I64),
        FillElision::Written,
        false,
    );
    assert_eq!(at_cap, HirAllocStrategy::StackAlloca);
    assert_eq!(past_cap, HirAllocStrategy::LibcUnzeroed);
}

#[test]
fn test_decide_array_repeat_char_fill_counts_four_bytes_per_element() {
    let fill = value(HirType::Char, HirExprKind::CharLiteral('\0'));
    let at_cap = decide_array_repeat(&fill, &int(8192, HirType::I64), FillElision::Written, false);
    let past_cap =
        decide_array_repeat(&fill, &int(8193, HirType::I64), FillElision::Written, false);
    assert_eq!(at_cap, HirAllocStrategy::StackAlloca);
    assert_eq!(past_cap, HirAllocStrategy::LibcZeroed);
}

#[test]
fn test_decide_array_repeat_f32_zero_fill_counts_four_bytes_per_element() {
    let fill = value(HirType::F32, HirExprKind::FloatLiteral(0.0));
    let at_cap = decide_array_repeat(&fill, &int(8192, HirType::I64), FillElision::Written, false);
    let past_cap =
        decide_array_repeat(&fill, &int(8193, HirType::I64), FillElision::Written, false);
    assert_eq!(at_cap, HirAllocStrategy::StackAlloca);
    assert_eq!(past_cap, HirAllocStrategy::LibcZeroed);
}

#[test]
fn test_decide_array_repeat_uninit_under_cap_is_libc_malloc_never_stack() {
    let strategy = decide_array_repeat(
        &int(0, HirType::I64),
        &int(8, HirType::I64),
        FillElision::Elided,
        false,
    );
    assert_eq!(strategy, HirAllocStrategy::LibcUnzeroed);
}

#[test]
fn test_decide_array_repeat_uninit_huge_is_huge_alloc() {
    let strategy = decide_array_repeat(
        &int(0, HirType::I64),
        &int(HUGE_I64_ELEMS, HirType::I64),
        FillElision::Elided,
        false,
    );
    assert_eq!(strategy, HirAllocStrategy::HugeUnzeroed);
}

#[test]
fn test_decide_array_repeat_headered_huge_zero_fill_is_libc_malloc() {
    let strategy = decide_array_repeat(
        &int(0, HirType::I64),
        &int(HUGE_I64_ELEMS, HirType::I64),
        FillElision::Written,
        true,
    );
    assert_eq!(strategy, HirAllocStrategy::LibcUnzeroed);
}

#[test]
fn test_decide_array_repeat_huge_exact_zero_fill_is_huge_calloc() {
    let strategy = decide_array_repeat(
        &int(0, HirType::I64),
        &int(HUGE_I64_ELEMS, HirType::I64),
        FillElision::Written,
        false,
    );
    assert_eq!(strategy, HirAllocStrategy::HugeZeroed);
}

#[test]
fn test_decide_array_repeat_one_below_huge_zero_fill_is_libc_calloc() {
    let strategy = decide_array_repeat(
        &int(0, HirType::I64),
        &int(HUGE_I64_ELEMS - 1, HirType::I64),
        FillElision::Written,
        false,
    );
    assert_eq!(strategy, HirAllocStrategy::LibcZeroed);
}

#[test]
fn test_decide_array_repeat_huge_exact_nonzero_fill_is_huge_alloc() {
    let strategy = decide_array_repeat(
        &int(ALL_ONES_FILL_I64, HirType::I64),
        &int(HUGE_I64_ELEMS, HirType::I64),
        FillElision::Written,
        false,
    );
    assert_eq!(strategy, HirAllocStrategy::HugeUnzeroed);
}

#[test]
fn test_decide_array_repeat_one_below_huge_nonzero_fill_is_libc_malloc() {
    let strategy = decide_array_repeat(
        &int(ALL_ONES_FILL_I64, HirType::I64),
        &int(HUGE_I64_ELEMS - 1, HirType::I64),
        FillElision::Written,
        false,
    );
    assert_eq!(strategy, HirAllocStrategy::LibcUnzeroed);
}

#[test]
fn test_decide_array_repeat_negative_count_is_libc_malloc() {
    let strategy = decide_array_repeat(
        &int(0, HirType::I64),
        &int(MINUS_ONE, HirType::I64),
        FillElision::Written,
        false,
    );
    assert_eq!(strategy, HirAllocStrategy::LibcUnzeroed);
}

#[test]
fn test_decide_array_repeat_overflowing_product_is_libc_malloc() {
    let strategy = decide_array_repeat(
        &int(0, HirType::I64),
        &int(i128::from(u64::MAX), HirType::I64),
        FillElision::Written,
        false,
    );
    assert_eq!(strategy, HirAllocStrategy::LibcUnzeroed);
}

#[test]
fn test_decide_array_repeat_dynamic_count_replicable_fill_is_libc_malloc() {
    let strategy = decide_array_repeat(
        &int(0, HirType::I64),
        &count_of(None),
        FillElision::Written,
        false,
    );
    assert_eq!(strategy, HirAllocStrategy::LibcUnzeroed);
}

/// `huge_tier::constant_count` narrows the literal with `n as u64`
/// after the sign filter, so `2^64 + 5` becomes the constant `5`. The count is
/// not representable, so it must not become a constant at all.
/// Root: `crates/2-sema/axle_sema_facts/src/ownership/huge_tier.rs` (`constant_count`).
#[test]
fn test_constant_count_above_u64_max_is_not_a_constant() {
    assert_eq!(
        huge_tier::constant_count(&int(ABOVE_U64, HirType::I64)),
        None
    );
}

/// follows from `constant_count`. A zero fill of `2^64 + 5`
/// elements is stamped a five-element frame slot.
#[test]
fn test_decide_array_repeat_count_above_u64_max_is_not_stack_alloca() {
    let strategy = decide_array_repeat(
        &int(0, HirType::I64),
        &int(ABOVE_U64, HirType::I64),
        FillElision::Written,
        false,
    );
    assert_ne!(strategy, HirAllocStrategy::StackAlloca);
}

// ── `new T[n]` routing ──────────────────────────────────────────────────

#[test]
fn test_decide_new_array_slot_cap_exact_confined_is_stack_alloca() {
    let m = buffer(
        HirType::I64,
        int(SLOT_I64_ELEMS, HirType::I64),
        true,
        DataInit::Zeroed,
        false,
    );
    assert_eq!(m.frame_region_bytes(), Some(STACK_ALLOC_BYTES_MAX));
    let (strategy, check) = decide_new_array(&m, ArrayHolder::Owned);
    assert_eq!(strategy, HirAllocStrategy::StackAlloca);
    assert_eq!(check, ArrayCountCheck::None);
}

#[test]
fn test_decide_new_array_one_past_slot_confined_is_arena_bump() {
    let m = buffer(
        HirType::I64,
        int(SLOT_I64_ELEMS + 1, HirType::I64),
        true,
        DataInit::Zeroed,
        false,
    );
    let (strategy, check) = decide_new_array(&m, ArrayHolder::Owned);
    assert_eq!(strategy, HirAllocStrategy::ArenaBump);
    assert_eq!(check, ArrayCountCheck::None);
}

#[test]
fn test_decide_new_array_one_past_slot_unconfined_is_libc_calloc() {
    let m = buffer(
        HirType::I64,
        int(SLOT_I64_ELEMS + 1, HirType::I64),
        false,
        DataInit::Zeroed,
        false,
    );
    let (strategy, _) = decide_new_array(&m, ArrayHolder::Owned);
    assert_eq!(strategy, HirAllocStrategy::LibcZeroed);
}

#[test]
fn test_decide_new_array_one_byte_elements_slot_boundary_follows_the_header() {
    let fits = buffer(
        HirType::I8,
        int(SLOT_I8_ELEMS, HirType::I64),
        true,
        DataInit::Zeroed,
        false,
    );
    let past = buffer(
        HirType::I8,
        int(SLOT_I8_ELEMS + 1, HirType::I64),
        true,
        DataInit::Zeroed,
        false,
    );
    assert_eq!(
        decide_new_array(&fits, ArrayHolder::Owned).0,
        HirAllocStrategy::StackAlloca
    );
    assert_eq!(
        decide_new_array(&past, ArrayHolder::Owned).0,
        HirAllocStrategy::ArenaBump
    );
}

#[test]
fn test_decide_new_array_bool_elements_slot_boundary_counts_one_byte() {
    let fits = buffer(
        HirType::Bool,
        int(SLOT_I8_ELEMS, HirType::I64),
        true,
        DataInit::Zeroed,
        false,
    );
    assert_eq!(
        decide_new_array(&fits, ArrayHolder::Owned).0,
        HirAllocStrategy::StackAlloca
    );
}

#[test]
fn test_decide_new_array_char_elements_slot_boundary_counts_four_bytes() {
    let fits = buffer(
        HirType::Char,
        int(SLOT_CHAR_ELEMS, HirType::I64),
        true,
        DataInit::Zeroed,
        false,
    );
    let past = buffer(
        HirType::Char,
        int(SLOT_CHAR_ELEMS + 1, HirType::I64),
        true,
        DataInit::Zeroed,
        false,
    );
    assert_eq!(
        decide_new_array(&fits, ArrayHolder::Owned).0,
        HirAllocStrategy::StackAlloca
    );
    assert_eq!(
        decide_new_array(&past, ArrayHolder::Owned).0,
        HirAllocStrategy::ArenaBump
    );
}

#[test]
fn test_decide_new_array_zero_count_confined_is_stack_without_guard() {
    let m = buffer(
        HirType::I64,
        int(0, HirType::I64),
        true,
        DataInit::Zeroed,
        false,
    );
    let (strategy, check) = decide_new_array(&m, ArrayHolder::Owned);
    assert_eq!(strategy, HirAllocStrategy::StackAlloca);
    assert_eq!(check, ArrayCountCheck::None);
}

/// A negative literal is not a count the frame or the arena can hold, so the
/// runtime non-negative guard must stay on whichever tier takes it.
#[test]
fn test_decide_new_array_negative_literal_confined_keeps_nonnegative_guard() {
    let m = buffer(
        HirType::I64,
        int(MINUS_ONE, HirType::I64),
        true,
        DataInit::Zeroed,
        false,
    );
    let (_, check) = decide_new_array(&m, ArrayHolder::Owned);
    assert_eq!(check, ArrayCountCheck::RequireNonNegative);
}

#[test]
fn test_decide_new_array_negative_literal_unconfined_is_libc_with_guard() {
    let m = buffer(
        HirType::I64,
        int(MINUS_ONE, HirType::I64),
        false,
        DataInit::Zeroed,
        false,
    );
    let (strategy, check) = decide_new_array(&m, ArrayHolder::Owned);
    assert_eq!(strategy, HirAllocStrategy::LibcZeroed);
    assert_eq!(check, ArrayCountCheck::RequireNonNegative);
}

#[test]
fn test_decide_new_array_huge_exact_zeroed_unconfined_is_huge_calloc() {
    let m = buffer(
        HirType::I64,
        int(HUGE_I64_ELEMS, HirType::I64),
        false,
        DataInit::Zeroed,
        false,
    );
    assert_eq!(
        decide_new_array(&m, ArrayHolder::Owned).0,
        HirAllocStrategy::HugeZeroed
    );
}

#[test]
fn test_decide_new_array_huge_exact_unzeroed_unconfined_is_huge_alloc() {
    let m = buffer(
        HirType::I64,
        int(HUGE_I64_ELEMS, HirType::I64),
        false,
        DataInit::Unzeroed,
        false,
    );
    assert_eq!(
        decide_new_array(&m, ArrayHolder::Owned).0,
        HirAllocStrategy::HugeUnzeroed
    );
}

#[test]
fn test_decide_new_array_huge_one_below_zeroed_is_libc_calloc() {
    let m = buffer(
        HirType::I64,
        int(HUGE_I64_ELEMS - 1, HirType::I64),
        false,
        DataInit::Zeroed,
        false,
    );
    assert_eq!(
        decide_new_array(&m, ArrayHolder::Owned).0,
        HirAllocStrategy::LibcZeroed
    );
}

/// The huge test compares the payload, so a payload one header short of the
/// floor stays on libc even though its allocation reaches it. The release gate
/// must agree with the router on that choice.
#[test]
fn test_decide_new_array_header_straddling_payload_below_floor_stays_libc() {
    let payload_elems = HUGE_I64_ELEMS - 1;
    let m = buffer(
        HirType::I64,
        int(payload_elems, HirType::I64),
        false,
        DataInit::Unzeroed,
        false,
    );
    let payload = payload_elems as u64 * DOUBLE_WORD_BYTES;
    assert!(payload + ARRAY_HEADER_SIZE > HUGE_PAGE_MIN_BYTES);
    let strategy = decide_new_array(&m, ArrayHolder::Owned).0;
    assert_eq!(strategy, HirAllocStrategy::LibcUnzeroed);
    assert!(!is_huge_tier_alloc(&route(new_array_expr(
        m,
        ArrayHolder::Owned
    ))));
}

#[test]
fn test_decide_new_array_huge_total_confined_goes_to_arena_not_huge() {
    let m = buffer(
        HirType::I64,
        int(HUGE_I64_ELEMS, HirType::I64),
        true,
        DataInit::Zeroed,
        false,
    );
    assert_eq!(
        decide_new_array(&m, ArrayHolder::Owned).0,
        HirAllocStrategy::ArenaBump
    );
}

/// a grown buffer is handed to `realloc`, which knows no mmap
/// block either. Codegen grows it with `emit_buffer_realloc` whatever the tier
/// stamped, and the huge release later frees it with `munmap`. The grown tier
/// must stay libc, as for a grown dynamic count.
/// Roots: `decide_new_array` huge arm (`strategy.rs`), `fill_tier.rs` doc,
/// `mem/new_array.rs` `new_array_core_with` (`supersedes` → `emit_buffer_realloc`).
#[test]
fn test_decide_new_array_grown_constant_huge_total_stays_libc() {
    let m = buffer(
        HirType::I64,
        int(HUGE_I64_ELEMS, HirType::I64),
        false,
        DataInit::Zeroed,
        true,
    );
    let strategy = decide_new_array(&m, ArrayHolder::Owned).0;
    assert_eq!(strategy, HirAllocStrategy::LibcUnzeroed);
}

#[test]
fn test_decide_new_array_grown_small_zeroed_stays_libc_malloc() {
    let m = buffer(
        HirType::I64,
        int(4, HirType::I64),
        false,
        DataInit::Zeroed,
        true,
    );
    assert_eq!(
        decide_new_array(&m, ArrayHolder::Owned).0,
        HirAllocStrategy::LibcUnzeroed
    );
}

#[test]
fn test_decide_new_array_unzeroed_dynamic_unconfined_is_libc_malloc() {
    let m = buffer(
        HirType::I64,
        count_of(None),
        false,
        DataInit::Unzeroed,
        false,
    );
    assert_eq!(
        decide_new_array(&m, ArrayHolder::Owned).0,
        HirAllocStrategy::LibcUnzeroed
    );
}

#[test]
fn test_decide_new_array_shared_holder_huge_total_is_shared_alloc() {
    let m = buffer(
        HirType::I64,
        int(HUGE_I64_ELEMS, HirType::I64),
        false,
        DataInit::Zeroed,
        false,
    );
    assert_eq!(
        decide_new_array(&m, ArrayHolder::Shared).0,
        HirAllocStrategy::SharedAlloc
    );
}

#[test]
fn test_decide_new_array_shared_holder_literal_count_needs_no_guard() {
    let m = buffer(
        HirType::I64,
        int(4, HirType::I64),
        false,
        DataInit::Zeroed,
        false,
    );
    let (_, check) = decide_new_array(&m, ArrayHolder::Shared);
    assert_eq!(check, ArrayCountCheck::None);
}

// ── The journal line of a `new T[n]` ────────────────────────────────────

#[test]
fn test_journal_confined_slot_files_one_frame_confined_line() {
    let m = buffer(
        HirType::I64,
        int(4, HirType::I64),
        true,
        DataInit::Zeroed,
        false,
    );
    let (strategy, check) = decide_new_array(&m, ArrayHolder::Owned);
    let lines = journal_of(&m, ArrayHolder::Owned, strategy, check);
    assert_eq!(lines.len(), 1);
    assert_eq!(
        lines[0].outcome,
        Outcome::Applied(Reason::FrameConfinedBuffer)
    );
}

#[test]
fn test_journal_unconfined_slot_files_static_size_then_escape() {
    let m = buffer(
        HirType::I64,
        int(4, HirType::I64),
        false,
        DataInit::Zeroed,
        false,
    );
    let (strategy, check) = decide_new_array(&m, ArrayHolder::Owned);
    let lines = journal_of(&m, ArrayHolder::Owned, strategy, check);
    assert_eq!(lines.len(), 2);
    assert_eq!(
        lines[0].outcome,
        Outcome::Applied(Reason::DeclaringInitConstCount)
    );
    assert_eq!(lines[1].outcome, Outcome::Declined(Blocker::EscapesFrame));
}

#[test]
fn test_journal_unconfined_dynamic_count_files_size_not_static_then_escape() {
    let m = buffer(HirType::I64, count_of(None), false, DataInit::Zeroed, false);
    let (strategy, check) = decide_new_array(&m, ArrayHolder::Owned);
    let lines = journal_of(&m, ArrayHolder::Owned, strategy, check);
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0].outcome, Outcome::Declined(Blocker::SizeNotStatic));
    assert_eq!(lines[1].outcome, Outcome::Declined(Blocker::EscapesFrame));
}

#[test]
fn test_journal_grown_confined_dynamic_count_files_realloc_refusal() {
    let m = buffer(HirType::I64, count_of(None), true, DataInit::Zeroed, true);
    let (strategy, check) = decide_new_array(&m, ArrayHolder::Owned);
    let lines = journal_of(&m, ArrayHolder::Owned, strategy, check);
    assert_eq!(lines.len(), 2);
    assert_eq!(
        lines[1].outcome,
        Outcome::Declined(Blocker::BufferGrownByRealloc)
    );
}

#[test]
fn test_journal_owning_element_confined_dynamic_count_files_elements_refusal() {
    let m = buffer(
        HirType::String,
        count_of(None),
        true,
        DataInit::Zeroed,
        false,
    );
    let (strategy, check) = decide_new_array(&m, ArrayHolder::Owned);
    let lines = journal_of(&m, ArrayHolder::Owned, strategy, check);
    assert_eq!(lines.len(), 2);
    assert_eq!(
        lines[1].outcome,
        Outcome::Declined(Blocker::ElementsOwnResources)
    );
}

#[test]
fn test_journal_confined_arena_shape_files_no_frame_refusal() {
    let m = buffer(HirType::I64, count_of(None), true, DataInit::Zeroed, false);
    let (strategy, check) = decide_new_array(&m, ArrayHolder::Owned);
    let lines = journal_of(&m, ArrayHolder::Owned, strategy, check);
    assert_eq!(lines.len(), 1);
    assert_eq!(
        lines[0].outcome,
        Outcome::Applied(Reason::FrameConfinedBuffer)
    );
}

#[test]
fn test_journal_shared_holder_files_one_shared_line() {
    let m = buffer(HirType::I64, count_of(None), false, DataInit::Zeroed, false);
    let (strategy, check) = decide_new_array(&m, ArrayHolder::Shared);
    let lines = journal_of(&m, ArrayHolder::Shared, strategy, check);
    assert_eq!(lines.len(), 1);
    assert_eq!(
        lines[0].outcome,
        Outcome::Applied(Reason::SharedHandleHoldsTheArray)
    );
}

#[test]
fn test_journal_huge_exact_size_unconfined_files_huge_then_escape() {
    let m = buffer(
        HirType::I64,
        int(HUGE_I64_ELEMS, HirType::I64),
        false,
        DataInit::Zeroed,
        false,
    );
    let (strategy, check) = decide_new_array(&m, ArrayHolder::Owned);
    let lines = journal_of(&m, ArrayHolder::Owned, strategy, check);
    assert_eq!(lines.len(), 2);
    assert_eq!(
        lines[0].outcome,
        Outcome::Applied(Reason::HugeTierExactSize)
    );
    assert_eq!(lines[1].outcome, Outcome::Declined(Blocker::EscapesFrame));
}

#[test]
fn test_journal_array_repeat_headered_declines_the_dynamic_slot() {
    let recording = recorder().expect("a fresh thread is not recording");
    record_array_repeat(
        HirNodeId::new(0),
        &int(0, HirType::I64),
        &int(4, HirType::I64),
        true,
        HirAllocStrategy::LibcUnzeroed,
    );
    let lines = recording.take();
    assert_eq!(lines.len(), 1);
    assert_eq!(
        lines[0].outcome,
        Outcome::Declined(Blocker::BufferStoredInDynamicSlot)
    );
}

#[test]
fn test_journal_array_repeat_constant_huge_applies_huge_tier() {
    let recording = recorder().expect("a fresh thread is not recording");
    record_array_repeat(
        HirNodeId::new(0),
        &int(0, HirType::I64),
        &int(HUGE_I64_ELEMS, HirType::I64),
        false,
        HirAllocStrategy::HugeZeroed,
    );
    let lines = recording.take();
    assert_eq!(
        lines[0].outcome,
        Outcome::Applied(Reason::HugeTierExactSize)
    );
}

#[test]
fn test_journal_array_repeat_dynamic_count_declines_size_not_static() {
    let recording = recorder().expect("a fresh thread is not recording");
    record_array_repeat(
        HirNodeId::new(0),
        &int(0, HirType::I64),
        &count_of(None),
        false,
        HirAllocStrategy::LibcUnzeroed,
    );
    let lines = recording.take();
    assert_eq!(lines[0].outcome, Outcome::Declined(Blocker::SizeNotStatic));
}

// ── The scope-exit release ──────────────────────────────────────────────

#[test]
fn test_classify_array_buffer_init_shared_holder_gets_no_drop() {
    let init = new_array_expr(
        buffer(HirType::I64, count_of(None), false, DataInit::Zeroed, false),
        ArrayHolder::Shared,
    );
    assert_eq!(classify_array_buffer_init(&init), None);
}

#[test]
fn test_classify_array_buffer_init_huge_new_array_frees_exact_size_with_header() {
    let init = new_array_expr(
        buffer(
            HirType::I64,
            int(HUGE_I64_ELEMS, HirType::I64),
            false,
            DataInit::Zeroed,
            false,
        ),
        ArrayHolder::Owned,
    );
    assert_eq!(
        classify_array_buffer_init(&route(init)),
        Some(ArrayBufferDrop {
            has_header: true,
            huge_size: Some(HUGE_PAGE_MIN_BYTES + ARRAY_HEADER_SIZE),
        })
    );
}

#[test]
fn test_classify_array_buffer_init_huge_repeat_frees_exact_size_headerless() {
    let init = repeat_expr(
        int(0, HirType::I64),
        int(HUGE_I64_ELEMS, HirType::I64),
        FillElision::Written,
        false,
    );
    assert_eq!(
        classify_array_buffer_init(&init),
        Some(ArrayBufferDrop {
            has_header: false,
            huge_size: Some(HUGE_PAGE_MIN_BYTES),
        })
    );
}

#[test]
fn test_classify_array_buffer_init_one_below_huge_gets_libc_free() {
    let init = new_array_expr(
        buffer(
            HirType::I64,
            int(HUGE_I64_ELEMS - 1, HirType::I64),
            false,
            DataInit::Zeroed,
            false,
        ),
        ArrayHolder::Owned,
    );
    assert_eq!(
        classify_array_buffer_init(&init),
        Some(ArrayBufferDrop {
            has_header: true,
            huge_size: None,
        })
    );
}

// ── Consistency grids ───────────────────────────────────────────────────

/// Frame, arena and slot answers stay apart over every shape, and the journal's
/// frame refusal names exactly the premise each buffer lacks.
#[test]
fn test_new_array_grid_frame_arena_and_journal_agree() {
    for elem in grid_elements() {
        for n in new_array_counts() {
            for confined in [false, true] {
                for grown in [false, true] {
                    for data_init in [DataInit::Zeroed, DataInit::Unzeroed] {
                        for holder in [ArrayHolder::Owned, ArrayHolder::Shared] {
                            let cell = format!(
                                "elem {elem:?}, count {n:?}, confined {confined}, grown {grown}, {data_init:?}, {holder:?}"
                            );
                            let m = buffer(elem.clone(), count_of(n), confined, data_init, grown);
                            let (strategy, check) = decide_new_array(&m, holder);
                            let frame = m.lives_in_frame();
                            let arena = m.lives_in_arena();
                            assert!(!(frame && arena), "{cell}");
                            assert_eq!(
                                m.frame_placement() == FramePlacement::Slot,
                                m.frame_region_bytes().is_some() && m.supersedes.is_none(),
                                "{cell}"
                            );
                            assert_eq!(
                                m.fits_the_arena(),
                                m.frame_placement() == FramePlacement::Arena,
                                "{cell}"
                            );
                            match holder {
                                ArrayHolder::Owned => {
                                    assert_eq!(
                                        strategy == HirAllocStrategy::StackAlloca,
                                        frame,
                                        "{cell}"
                                    );
                                    assert_eq!(
                                        strategy == HirAllocStrategy::ArenaBump,
                                        arena,
                                        "{cell}"
                                    );
                                }
                                ArrayHolder::Shared => {
                                    assert_eq!(strategy, HirAllocStrategy::SharedAlloc, "{cell}");
                                }
                            }
                            if class_of(strategy) == TierClass::Huge {
                                assert!(!frame && !arena, "{cell}");
                            }
                            let lines = journal_of(&m, holder, strategy, check);
                            let refusal = match holder {
                                ArrayHolder::Owned if !frame && !arena => {
                                    Some(expected_frame_refusal(&m))
                                }
                                ArrayHolder::Owned | ArrayHolder::Shared => None,
                            };
                            assert_eq!(lines.len(), 1 + usize::from(refusal.is_some()), "{cell}");
                            assert!(
                                lines
                                    .iter()
                                    .all(|line| line.subject == Subject::AllocationTier),
                                "{cell}"
                            );
                            if let Some(blocker) = refusal {
                                assert_eq!(lines[1].outcome, Outcome::Declined(blocker), "{cell}");
                            }
                        }
                    }
                }
            }
        }
    }
}

/// The scope-exit release reads the same classifiers as the router: a buffer
/// reclaimed by its frame or arena never gets a free, a libc or huge buffer
/// always does, and the huge gate agrees with the router's huge choice.
#[test]
fn test_new_array_grid_release_plan_agrees_with_router() {
    for elem in grid_elements() {
        for n in new_array_counts() {
            for confined in [false, true] {
                for grown in [false, true] {
                    for data_init in [DataInit::Zeroed, DataInit::Unzeroed] {
                        for holder in [ArrayHolder::Owned, ArrayHolder::Shared] {
                            let cell = format!(
                                "elem {elem:?}, count {n:?}, confined {confined}, grown {grown}, {data_init:?}, {holder:?}"
                            );
                            let make = || {
                                new_array_expr(
                                    buffer(elem.clone(), count_of(n), confined, data_init, grown),
                                    holder,
                                )
                            };
                            let routed = route(make());
                            let routed_strategy = match &routed.kind {
                                HirExprKind::NewArray(m) => m.strategy,
                                other => panic!("a NewArray stays a NewArray, got {other:?}"),
                            };
                            let class = class_of(routed_strategy);
                            let plan = classify_array_buffer_init(&make());
                            assert_eq!(
                                plan.is_none(),
                                matches!(class, TierClass::Frame | TierClass::Shared),
                                "{cell}"
                            );
                            assert_eq!(
                                reclaimed_with_frame(&make()),
                                class == TierClass::Frame,
                                "{cell}"
                            );
                            let classified = array_buffer_strategy(&make())
                                .expect("a NewArray has a tier the release reads");
                            assert_eq!(class_of(classified), class, "{cell}");
                            if let Some(plan_drop) = plan {
                                assert_eq!(
                                    plan_drop.has_header,
                                    holder == ArrayHolder::Owned,
                                    "{cell}"
                                );
                                assert_eq!(
                                    plan_drop.huge_size.is_some(),
                                    class == TierClass::Huge,
                                    "{cell}"
                                );
                            }
                            if holder == ArrayHolder::Owned {
                                let huge_gate = is_huge_tier_alloc(&routed);
                                if class == TierClass::Huge {
                                    assert!(huge_gate, "{cell}");
                                }
                                if class == TierClass::Libc {
                                    assert!(!huge_gate, "{cell}");
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Every `T[N](v)` shape: the router's stamp agrees with the classifier, the
/// stack tier needs the fill byte and the cap, the zero flag follows the byte,
/// and the release of a frame-reclaimed buffer is withheld.
#[test]
fn test_array_repeat_grid_router_release_and_fill_agree() {
    for (elem, literal, elem_bytes) in grid_fills() {
        let fill = || value(elem.clone(), fill_kind(literal));
        for n in repeat_counts() {
            for fill_elision in [FillElision::Written, FillElision::Elided] {
                for headered in [false, true] {
                    let cell =
                        format!("elem {elem:?}, count {n:?}, fill elision {fill_elision:?}, headered {headered}");
                    let make = || repeat_expr(fill(), count_of(n), fill_elision, headered);
                    let routed = routed_repeat(make());
                    let decided =
                        decide_array_repeat(&fill(), &count_of(n), fill_elision, headered);
                    assert_eq!(routed.strategy, decided, "{cell}");

                    let payload = n
                        .filter(|c| *c >= 0)
                        .and_then(|c| u64::try_from(c).ok())
                        .and_then(|c| c.checked_mul(elem_bytes));
                    let under_cap = payload.is_some_and(|p| p <= STACK_ALLOC_BYTES_MAX);
                    assert_eq!(
                        routed.strategy == HirAllocStrategy::StackAlloca,
                        !fill_elision.is_elided()
                            && !headered
                            && routed.fill_byte.is_some()
                            && under_cap,
                        "{cell}"
                    );
                    let expected_data_init = match routed.fill_byte {
                        Some(0) => DataInit::Zeroed,
                        Some(_) | None => DataInit::Unzeroed,
                    };
                    assert_eq!(routed.data_init, expected_data_init, "{cell}");

                    let class = class_of(routed.strategy);
                    assert_eq!(
                        class == TierClass::Huge,
                        !headered && payload.is_some_and(|p| p >= HUGE_PAGE_MIN_BYTES),
                        "{cell}"
                    );

                    let plan = classify_array_buffer_init(&make());
                    assert_eq!(plan.is_none(), class == TierClass::Frame, "{cell}");
                    if let Some(plan_drop) = plan {
                        assert_eq!(plan_drop.has_header, headered, "{cell}");
                        let expected_huge = match class {
                            TierClass::Huge => payload,
                            _ => None,
                        };
                        assert_eq!(plan_drop.huge_size, expected_huge, "{cell}");
                    }
                    let classified = array_buffer_strategy(&make())
                        .expect("an ArrayRepeat has a tier the release reads");
                    assert_eq!(class_of(classified), class, "{cell}");

                    let pre_flip = class_of(decide_array_repeat(
                        &fill(),
                        &count_of(n),
                        FillElision::Written,
                        false,
                    ));
                    assert_eq!(
                        array_repeat_freed_when_uninit(&fill(), &count_of(n)),
                        pre_flip != TierClass::Frame,
                        "{cell}"
                    );
                }
            }
        }
    }
}

/// `is_huge_tier_alloc` ignores `headered`, but the
/// router sends a headered repeat to libc. The reclaim gate then refuses to free
/// a libc buffer, which leaks it rather than corrupts. A headered repeat of a
/// huge constant must not count as huge.
/// Roots: `axle_sema_facts/src/ownership/reclaim.rs` (`ArrayRepeat` arm) and
/// `strategy.rs` `decide_array_repeat` (`if headered { return LibcUnzeroed }`).
#[test]
fn test_is_huge_tier_alloc_agrees_with_router_for_headered_repeat() {
    let routed = route(repeat_expr(
        int(0, HirType::I64),
        int(HUGE_I64_ELEMS, HirType::I64),
        FillElision::Written,
        true,
    ));
    assert!(!is_huge_tier_alloc(&routed));
}
