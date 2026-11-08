//! Unit tests for the length-source completion.
//!
//! The pass exists to fold a *second* source of truth into the stamp, so what
//! must be locked is which source wins and which receivers are left alone —
//! a wrong precedence silently swaps a compile-time length for a header load
//! (or worse, the reverse) in every guard codegen emits.

use axle_diagnostics::Span;
use axle_hir::{AccessBytes, BoundsCheckPolicy, HirIndexExpr, HirNodeId, HirType, IndexSignedness};

use super::*;

fn local_expr(id: u32, ty: HirType) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        ty,
        HirExprKind::Local(LocalId::new(id)),
    )
}

/// An `arr[0]` read whose receiver is local `id`, stamped `len`.
fn index_expr(id: u32, len: HirLenSource) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(1),
        Span::dummy(),
        HirType::I32,
        HirExprKind::Index(HirIndexExpr {
            receiver: Box::new(local_expr(id, HirType::HeapOwned(Box::new(HirType::I32)))),
            idx: Box::new(HirExpr::new(
                HirNodeId::new(2),
                Span::dummy(),
                HirType::I64,
                HirExprKind::IntLiteral(0),
            )),
            check: BoundsCheckPolicy::Checked,
            idx_signedness: IndexSignedness::KnownNonNeg,
            len_source: len,
            bytes: AccessBytes::default(),
        }),
    )
}

fn completed(id: u32, len: HirLenSource, counts: &[(u32, u64)]) -> HirLenSource {
    completed_rebound(id, len, counts, &[])
}

/// [`completed`] with an explicit set of re-bound locals — the second half of
/// the decision, and the one whose wrong answer un-guards an overrun.
fn completed_rebound(
    id: u32,
    len: HirLenSource,
    counts: &[(u32, u64)],
    rebound: &[u32],
) -> HirLenSource {
    let mut pass = Complete {
        buf_counts: counts.iter().map(|&(l, n)| (LocalId::new(l), n)).collect(),
        rebound: rebound.iter().map(|&l| LocalId::new(l)).collect(),
    };
    let mut expr = index_expr(id, len);
    pass.visit_expr(&mut expr);
    match &expr.kind {
        HirExprKind::Index(i) => i.len_source,
        _ => HirLenSource::Unknown,
    }
}

#[test]
fn test_len_source_unknown_receiver_with_a_const_count_becomes_that_constant() {
    // The case the pass is for: a `malloc<T>(16)` buffer types as `HeapOwned`,
    // so lowering could stamp nothing, but the declaring local knows the count.
    assert_eq!(
        completed(3, HirLenSource::Unknown, &[(3, 16)]),
        HirLenSource::Const(16)
    );
}

#[test]
fn test_len_source_header_loses_to_the_declaring_locals_constant() {
    // Both describe the same buffer, and the constant is the more precise
    // description — the precedence codegen's if-chain had, moved to a stamp.
    // A flipped precedence emits a header load where a `[N x T]` guard belongs
    // and costs every such loop its SCEV proof.
    assert_eq!(
        completed(3, HirLenSource::Header, &[(3, 16)]),
        HirLenSource::Const(16)
    );
}

#[test]
fn test_len_source_untouched_when_the_local_has_no_const_count() {
    // No second source ⟹ the lowering-time stamp stands, in both directions.
    assert_eq!(
        completed(3, HirLenSource::Header, &[(9, 16)]),
        HirLenSource::Header
    );
    assert_eq!(
        completed(3, HirLenSource::Unknown, &[(9, 16)]),
        HirLenSource::Unknown
    );
}

#[test]
fn test_len_source_untouched_for_a_non_local_receiver() {
    // A field / call / index receiver has no declaring local to consult; the
    // count table must not be applied to it by position or by accident.
    let pass = Complete {
        buf_counts: [(LocalId::new(3), 16u64)].into_iter().collect(),
        rebound: Default::default(),
    };
    let receiver = HirExpr::new(
        HirNodeId::new(9),
        Span::dummy(),
        HirType::HeapOwned(Box::new(HirType::I32)),
        HirExprKind::SelfExpr,
    );
    assert_eq!(pass.buffer_len(&receiver), None);
}

#[test]
fn test_len_source_completion_reaches_a_write_target() {
    // `arr[i] = v` is guarded exactly like a read, so the store path must be
    // completed too — an lvalue left at `Unknown` would emit no guard at all
    // once codegen reads only the stamp.
    let mut pass = Complete {
        buf_counts: [(LocalId::new(3), 8u64)].into_iter().collect(),
        rebound: Default::default(),
    };
    let mut lv = HirLValue::Index {
        receiver: Box::new(local_expr(3, HirType::HeapOwned(Box::new(HirType::I32)))),
        idx: Box::new(HirExpr::new(
            HirNodeId::new(2),
            Span::dummy(),
            HirType::I64,
            HirExprKind::IntLiteral(0),
        )),
        check: BoundsCheckPolicy::Checked,
        idx_signedness: IndexSignedness::KnownNonNeg,
        len_source: HirLenSource::Unknown,
        bytes: AccessBytes::default(),
    };
    pass.visit_lvalue(&mut lv);
    let stamped = match lv {
        HirLValue::Index {
            receiver: _,
            idx: _,
            check: _,
            idx_signedness: _,
            len_source,
            ..
        } => len_source,
        _ => HirLenSource::Unknown,
    };
    assert_eq!(stamped, HirLenSource::Const(8));
}

#[test]
fn test_len_source_rebound_buffer_falls_back_to_the_header() {
    // A re-bound local's count belongs to the *first* buffer, so it is not a
    // length — but dropping it would leave `Unknown`, which emits no guard at
    // all. Such a buffer types as `HeapOwned<T>`, so its lowering stamp is
    // already `Unknown`: without this downgrade a shrunk buffer is written past
    // its end with nothing to stop it.
    assert_eq!(
        completed_rebound(3, HirLenSource::Unknown, &[(3, 64)], &[3]),
        HirLenSource::Header
    );
}

/// `.length` on a frame-resident buffer is its constant count: a header read of
/// a slot re-initialised in a loop is one LLVM may hoist above the store that
/// writes it. A neighbour's buffer keeps the header reading it was lowered with.
#[test]
fn test_len_source_frame_buffer_length_is_its_constant_count() {
    let counts: HashMap<LocalId, u64> = [(LocalId::new(3), 16u64)].into_iter().collect();
    let rebound = HashSet::new();
    let length_of = |id: u32| {
        let mut expr = HirExpr::new(
            HirNodeId::new(3),
            Span::dummy(),
            HirType::I64,
            HirExprKind::ArrayLen(axle_hir::HirArrayLen {
                receiver: Box::new(local_expr(id, HirType::HeapOwned(Box::new(HirType::I32)))),
                len_source: HirLenSource::Header,
            }),
        );
        FrameLengths {
            counts: &counts,
            rebound: &rebound,
        }
        .visit_expr(&mut expr);
        match &expr.kind {
            HirExprKind::ArrayLen(len) => len.len_source,
            _ => HirLenSource::Unknown,
        }
    };
    assert_eq!(length_of(3), HirLenSource::Const(16));
    assert_eq!(length_of(9), HirLenSource::Header);
}

/// A frame-resident buffer the body re-binds: the count belongs to the *first*
/// buffer, so `.length` must keep the header load rather than the constant —
/// the same downgrade `Complete::buffer_len` performs for an element access.
#[test]
fn test_len_source_rebound_frame_buffer_length_keeps_the_header() {
    let counts: HashMap<LocalId, u64> = [(LocalId::new(3), 16u64)].into_iter().collect();
    let rebound: HashSet<LocalId> = [LocalId::new(3)].into_iter().collect();
    let mut expr = HirExpr::new(
        HirNodeId::new(3),
        Span::dummy(),
        HirType::I64,
        HirExprKind::ArrayLen(axle_hir::HirArrayLen {
            receiver: Box::new(local_expr(3, HirType::HeapOwned(Box::new(HirType::I32)))),
            len_source: HirLenSource::Header,
        }),
    );
    FrameLengths {
        counts: &counts,
        rebound: &rebound,
    }
    .visit_expr(&mut expr);
    assert_eq!(
        match &expr.kind {
            HirExprKind::ArrayLen(len) => len.len_source,
            _ => HirLenSource::Unknown,
        },
        HirLenSource::Header,
        "a re-bound buffer's count is not its length"
    );
}

/// Only a declaration whose `malloc<T>(k)` the frame holds names a count: the
/// verdict alone is not enough, and neither is the shape.
#[test]
fn test_len_source_frame_buffer_counts_need_the_verdict_and_the_shape() {
    use axle_hir::{FrameConfinement, HirAllocStrategy, HirMallocArray, MallocRuntimeCheck};

    let declare = |local: u32, confinement: FrameConfinement, count: i128| {
        let init = HirExpr::new(
            HirNodeId::new(1),
            Span::dummy(),
            HirType::HeapOwned(Box::new(HirType::I64)),
            HirExprKind::MallocArray(HirMallocArray {
                init: Default::default(),
                elem: HirType::I64,
                count: Box::new(HirExpr::new(
                    HirNodeId::new(2),
                    Span::dummy(),
                    HirType::I64,
                    HirExprKind::IntLiteral(count),
                )),
                strategy: HirAllocStrategy::default(),
                runtime_check: MallocRuntimeCheck::default(),
                zero_data: false,
                supersedes: None,
                confinement,
            }),
        );
        HirStmt::new(
            HirStmtKind::VariableDecl(axle_hir::HirVariableDecl {
                local: LocalId::new(local),
                name: "buf".into(),
                ty: HirType::HeapOwned(Box::new(HirType::I64)),
                init: Some(init),
                mutability: axle_common::Mutability::Immutable,
            }),
            Span::dummy(),
        )
    };
    let body = HirBlock::new(
        vec![
            declare(1, FrameConfinement::Confined, 16),
            declare(2, FrameConfinement::Escapes, 16),
            declare(3, FrameConfinement::Confined, 1 << 20),
        ],
        Span::dummy(),
    );
    let found = FrameBufferCounts::of(&body);
    assert_eq!(found.counts.get(&LocalId::new(1)), Some(&16));
    assert_eq!(found.counts.get(&LocalId::new(2)), None);
    assert_eq!(found.counts.get(&LocalId::new(3)), None);
}

#[test]
fn test_len_source_rebinding_another_local_does_not_downgrade_this_one() {
    // The downgrade is keyed on the receiver's own local — a neighbour's
    // re-binding must not cost this buffer its compile-time length.
    assert_eq!(
        completed_rebound(3, HirLenSource::Unknown, &[(3, 64)], &[9]),
        HirLenSource::Const(64)
    );
}
