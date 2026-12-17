//! Unit tests for the length-source completion.
//!
//! The pass exists to fold a *second* source of truth into the stamp, so what
//! must be locked is which source wins and which receivers are left alone —
//! a wrong precedence silently swaps a compile-time length for a header load
//! (or worse, the reverse) in every guard codegen emits.

use axle_diagnostics::Span;
use axle_hir_core::ids::{HirNodeId, ParamId};
use axle_hir_core::stamp::Stamped;
use axle_hir_core::ty::HirType;
use axle_hir_core::vector::{VectorElem, VectorOp, VectorShape};
use axle_hir_core::verdict::{AccessBytes, BoundsCheckPolicy, IndexSignedness};

use axle_hir::expr::{CallEffect, HirAssignExpr, HirCallExpr, HirIndexExpr};
use axle_hir::program::HirFunction;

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
            check: Stamped::conservative(BoundsCheckPolicy::Checked),
            idx_signedness: IndexSignedness::KnownNonNeg,
            len_source: len,
            bytes: AccessBytes::default(),
        }),
    )
}

/// The door's answer over the `declared` counts, read against a body that
/// assigns each `rebound` local once — the re-binding the door is there to see.
fn door(declared: &[(u32, u64)], rebound: &[u32]) -> BufferCounts {
    let rebinds = rebound
        .iter()
        .map(|&local| {
            let assign = HirExpr::new(
                HirNodeId::new(5),
                Span::dummy(),
                HirType::Unit,
                HirExprKind::Assign(HirAssignExpr {
                    target: HirLValue::Local(LocalId::new(local)),
                    value: Box::new(local_expr(
                        local,
                        HirType::HeapOwned(Box::new(HirType::I32)),
                    )),
                }),
            );
            HirStmt::new(HirStmtKind::Expression(assign), Span::dummy())
        })
        .collect();
    BufferCounts::with_declarations(
        &HirBlock::new(rebinds, Span::dummy()),
        &[],
        declared
            .iter()
            .map(|&(local, count)| (LocalId::new(local), count)),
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
        counts: door(counts, rebound),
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
    // The case the pass is for: a `new T[16]` buffer types as `HeapOwned`,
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

/// The parameter the call-site fixtures index through.
const GRANTED_PARAM: u32 = 0;

/// The elements the one caller of the fixture function passes.
const GRANTED_COUNT: u64 = 64;

/// The stamp of an `arr[0]` read through parameter [`GRANTED_PARAM`], after the
/// pass over a function whose caller grants it `grant` elements and whose body is
/// `body`.
fn completed_param(len: HirLenSource, grant: Option<u64>, body: Vec<HirStmt>) -> HirLenSource {
    let function = HirFunction {
        body: HirBlock::new(body, Span::dummy()),
        entry_buffer_counts: grant
            .map(|count| (ParamId::new(GRANTED_PARAM), count))
            .into_iter()
            .collect(),
        ..Default::default()
    };
    let mut pass = Complete {
        counts: BufferCounts::of_function(&function),
    };
    let mut expr = index_expr(0, len);
    let HirExprKind::Index(index) = &mut expr.kind else {
        panic!("the fixture builds an index read");
    };
    index.receiver.kind = HirExprKind::Param(ParamId::new(GRANTED_PARAM));
    pass.visit_expr(&mut expr);
    let HirExprKind::Index(index) = &expr.kind else {
        panic!("the completed read is still an index");
    };
    index.len_source
}

/// `param = param;` — the body hands the parameter another buffer.
fn rebinding_param() -> HirStmt {
    let read = HirExpr::new(
        HirNodeId::new(6),
        Span::dummy(),
        HirType::HeapOwned(Box::new(HirType::I32)),
        HirExprKind::Param(ParamId::new(GRANTED_PARAM)),
    );
    let assign = HirExpr::new(
        HirNodeId::new(7),
        Span::dummy(),
        HirType::Unit,
        HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Param(ParamId::new(GRANTED_PARAM)),
            value: Box::new(read),
        }),
    );
    HirStmt::new(HirStmtKind::Expression(assign), Span::dummy())
}

#[test]
fn test_len_source_param_the_caller_grants_a_count_reads_that_constant() {
    // A split-off function's one caller passes a buffer of known size, so the
    // header the parameter's type stamped loses to the constant.
    assert_eq!(
        completed_param(HirLenSource::Header, Some(GRANTED_COUNT), vec![]),
        HirLenSource::Const(GRANTED_COUNT)
    );
}

#[test]
fn test_len_source_param_the_body_rebinds_keeps_its_header() {
    // The grant is the argument at entry: a body that re-binds the parameter
    // indexes another buffer, which only its header describes.
    assert_eq!(
        completed_param(
            HirLenSource::Header,
            Some(GRANTED_COUNT),
            vec![rebinding_param()]
        ),
        HirLenSource::Header
    );
}

#[test]
fn test_len_source_param_nobody_grants_is_untouched() {
    for len in [HirLenSource::Header, HirLenSource::Unknown] {
        assert_eq!(completed_param(len, None, vec![]), len);
    }
}

#[test]
fn test_len_source_untouched_for_a_non_local_receiver() {
    // A field / call / index receiver has no declaring local to consult; the
    // count table must not be applied to it by position or by accident.
    let pass = Complete {
        counts: door(&[(3, 16)], &[]),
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
        counts: door(&[(3, 8)], &[]),
    };
    let mut lv = HirLValue::Index {
        receiver: Box::new(local_expr(3, HirType::HeapOwned(Box::new(HirType::I32)))),
        idx: Box::new(HirExpr::new(
            HirNodeId::new(2),
            Span::dummy(),
            HirType::I64,
            HirExprKind::IntLiteral(0),
        )),
        check: Stamped::conservative(BoundsCheckPolicy::Checked),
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
    let fixed: HashMap<LocalId, u64> = [(LocalId::new(3), 16u64)].into_iter().collect();
    let counts = door(&[(3, 16)], &[]);
    let length_of = |id: u32| {
        let mut expr = HirExpr::new(
            HirNodeId::new(3),
            Span::dummy(),
            HirType::I64,
            HirExprKind::ArrayLen(axle_hir::expr::HirArrayLen {
                receiver: Box::new(local_expr(id, HirType::HeapOwned(Box::new(HirType::I32)))),
                len_source: HirLenSource::Header,
            }),
        );
        FixedLengths {
            fixed: &fixed,
            counts: &counts,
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
    let fixed: HashMap<LocalId, u64> = [(LocalId::new(3), 16u64)].into_iter().collect();
    let counts = door(&[(3, 16)], &[3]);
    let mut expr = HirExpr::new(
        HirNodeId::new(3),
        Span::dummy(),
        HirType::I64,
        HirExprKind::ArrayLen(axle_hir::expr::HirArrayLen {
            receiver: Box::new(local_expr(3, HirType::HeapOwned(Box::new(HirType::I32)))),
            len_source: HirLenSource::Header,
        }),
    );
    FixedLengths {
        fixed: &fixed,
        counts: &counts,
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

/// Only a declaration whose `new T[k]` the frame holds names a count: the
/// verdict alone is not enough, and neither is the shape.
#[test]
fn test_len_source_frame_buffer_counts_need_the_verdict_and_the_shape() {
    use axle_common::DataInit;
    use axle_hir_core::verdict::{FrameConfinement, HirAllocStrategy};

    use axle_hir::expr::HirNewArray;

    let declare = |local: u32, confinement: FrameConfinement, count: i128| {
        let init = HirExpr::new(
            HirNodeId::new(1),
            Span::dummy(),
            HirType::HeapOwned(Box::new(HirType::I64)),
            HirExprKind::NewArray(HirNewArray {
                elem: HirType::I64,
                count: Box::new(HirExpr::new(
                    HirNodeId::new(2),
                    Span::dummy(),
                    HirType::I64,
                    HirExprKind::IntLiteral(count),
                )),
                strategy: HirAllocStrategy::default(),
                count_proof: Box::default(),
                data_init: DataInit::default(),
                supersedes: None,
                confinement,
            }),
        );
        HirStmt::new(
            HirStmtKind::VariableDecl(axle_hir::stmt::HirVariableDecl {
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
    let found = DeclaredCounts::of(&body);
    assert_eq!(found.frame.get(&LocalId::new(1)), Some(&16));
    assert_eq!(found.frame.get(&LocalId::new(2)), None);
    assert_eq!(found.frame.get(&LocalId::new(3)), None);
}

/// The local an array literal declares in the literal-count tests.
const LITERAL_LOCAL: u32 = 4;

/// The elements the literal-count tests declare their local with.
const LITERAL_ELEMENTS: i64 = 4;

/// `let a : i32[] = [0, 1, .., n - 1]` as the front end spells it: a literal
/// bound to a `T[]` is the headered buffer form.
fn declare_literal(elements: i64) -> HirStmt {
    let array = HirType::Array {
        size: axle_hir_core::ty::ArraySize::Dynamic,
        elem: Box::new(HirType::I32),
    };
    let values = (0..elements)
        .map(|v| {
            HirExpr::new(
                HirNodeId::new(20),
                Span::dummy(),
                HirType::I32,
                HirExprKind::IntLiteral(i128::from(v)),
            )
        })
        .collect();
    HirStmt::new(
        HirStmtKind::VariableDecl(axle_hir::stmt::HirVariableDecl {
            local: LocalId::new(LITERAL_LOCAL),
            name: "a".into(),
            ty: array.clone(),
            init: Some(HirExpr::new(
                HirNodeId::new(21),
                Span::dummy(),
                array,
                HirExprKind::HeapArrayInit {
                    elements: values,
                    strategy: Default::default(),
                },
            )),
            mutability: Default::default(),
        }),
        Span::dummy(),
    )
}

/// An array literal fixes its local's count, and nothing makes it a frame
/// buffer: the two tables answer different questions.
#[test]
fn test_len_source_array_literal_fixes_its_locals_count() {
    let body = HirBlock::new(vec![declare_literal(LITERAL_ELEMENTS)], Span::dummy());
    let found = DeclaredCounts::of(&body);
    let count = u64::try_from(LITERAL_ELEMENTS).expect("a small positive count");
    assert_eq!(
        found.literal.get(&LocalId::new(LITERAL_LOCAL)),
        Some(&count)
    );
    assert_eq!(found.frame.get(&LocalId::new(LITERAL_LOCAL)), None);
    assert_eq!(
        found.fixed().get(&LocalId::new(LITERAL_LOCAL)),
        Some(&count)
    );
}

/// The literal's count completes an index into it; a re-binding takes the
/// count away, exactly as it does a `new T[k]`'s.
#[test]
fn test_len_source_array_literal_count_completes_an_index_unless_rebound() {
    let count = u64::try_from(LITERAL_ELEMENTS).expect("a small positive count");
    assert_eq!(
        completed(
            LITERAL_LOCAL,
            HirLenSource::Header,
            &[(LITERAL_LOCAL, count)]
        ),
        HirLenSource::Const(count)
    );
    assert_eq!(
        completed_rebound(
            LITERAL_LOCAL,
            HirLenSource::Header,
            &[(LITERAL_LOCAL, count)],
            &[LITERAL_LOCAL]
        ),
        HirLenSource::Header
    );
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

/// `i32x8.<op>(local, 0)`, unstamped.
fn lane_call(op: VectorOp, buffer: u32) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(3),
        Span::dummy(),
        HirType::Unit,
        HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::VectorBuiltin {
                shape: VectorShape::new(VectorElem::I32, 8),
                op,
            },
            args: vec![
                local_expr(buffer, HirType::HeapOwned(Box::new(HirType::I32))),
                HirExpr::new(
                    HirNodeId::new(4),
                    Span::dummy(),
                    HirType::I64,
                    HirExprKind::IntLiteral(0),
                ),
            ],
            callee_span: Span::dummy(),
            effect: CallEffect::default(),
        }),
    )
}

/// The buffer length the pass leaves on a lane call over local `buffer`.
fn lane_buffer_len(
    op: VectorOp,
    buffer: u32,
    counts: &[(u32, u64)],
    rebound: &[u32],
) -> HirLenSource {
    let mut pass = Complete {
        counts: door(counts, rebound),
    };
    let mut expr = lane_call(op, buffer);
    pass.visit_expr(&mut expr);
    match &expr.kind {
        HirExprKind::Call(call) => call.effect.buffer_len(),
        _ => HirLenSource::Unknown,
    }
}

#[test]
fn test_len_source_lane_load_over_a_counted_local_carries_the_constant() {
    for op in [VectorOp::Load, VectorOp::Store, VectorOp::StoreCompressed] {
        assert_eq!(
            lane_buffer_len(op, 3, &[(3, 16)], &[]),
            HirLenSource::Const(16)
        );
    }
}

/// The count belongs to the first buffer of a re-bound local, and the lanes are
/// unchecked, so neither the stale constant nor a header answer is stamped.
#[test]
fn test_len_source_lane_load_over_a_rebound_local_carries_no_length() {
    assert_eq!(
        lane_buffer_len(VectorOp::Load, 3, &[(3, 16)], &[3]),
        HirLenSource::Unknown
    );
}

#[test]
fn test_len_source_lane_load_over_an_uncounted_local_carries_no_length() {
    assert_eq!(
        lane_buffer_len(VectorOp::Load, 3, &[(9, 16)], &[]),
        HirLenSource::Unknown
    );
}

/// A vector call that addresses no buffer keeps the default, unread.
#[test]
fn test_len_source_lane_call_that_addresses_no_buffer_is_left_alone() {
    assert_eq!(
        lane_buffer_len(VectorOp::Fma, 3, &[(3, 16)], &[]),
        HirLenSource::Unknown
    );
}
