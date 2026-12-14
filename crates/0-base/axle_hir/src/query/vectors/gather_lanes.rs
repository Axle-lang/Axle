//! Which literal vector lists are a gather: every lane a guarded read of one
//! fixed-size buffer at an index of its own.
//!
//! The shape is `axle_hir`'s to classify; the rewrite that builds the
//! [`VectorOp::Gather`] from it is a sema pass. Entry: any expression. Exit: the
//! buffer, the lane indexes and the element count the guards compare against,
//! or `None` — the list stays as written.
//!
//! Which way the refusals run: every gate declines. A list left as it is
//! evaluates its lanes one by one and is always correct, while a gather minted
//! over a lane that reads anything else, or that is guarded differently, would
//! change what the program observes.

use std::num::NonZeroU32;

use axle_hir_core::ids::{LocalId, ParamId};
use axle_hir_core::ty::HirType;
use axle_hir_core::vector::{VectorOp, VectorShape};
use axle_hir_core::verdict::{BoundsCheckPolicy, HirLenSource};

use crate::expr::{HirCallTarget, HirExpr, HirExprKind, HirIndexExpr};

/// The operands of the gather a literal vector list stands for, owned so the list
/// can be rewritten in place while they are read.
#[derive(Debug, Clone)]
pub struct GatherLanes {
    /// The buffer every lane reads.
    pub buffer: HirExpr,
    /// The index of each lane, in lane order.
    pub indices: Vec<HirExpr>,
    /// The constant element count each lane's guard compares against.
    pub element_count: NonZeroU32,
}

/// The binding a lane's receiver names. Two lanes read one buffer only when they
/// name the same binding: any other receiver expression could evaluate to a
/// different buffer each time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Binding {
    Local(LocalId),
    Param(ParamId),
}

impl Binding {
    fn named_by(expr: &HirExpr) -> Option<Self> {
        if let HirExprKind::Local(id) = &expr.kind {
            return Some(Binding::Local(*id));
        }

        if let HirExprKind::Param(id) = &expr.kind {
            return Some(Binding::Param(*id));
        }
        None
    }
}

/// One lane read as a guarded access to a binding's buffer.
struct LaneRead<'a> {
    binding: Binding,
    access: &'a HirIndexExpr,
    element_count: NonZeroU32,
}

impl HirExpr {
    /// The gather this expression stands for: a literal vector list of exactly
    /// the shape's lanes, each lane `buf[i]` over the same buffer binding.
    ///
    /// A lane qualifies when its read is guarded (never an `unsafe` waiver, whose
    /// out-of-range read the gather would turn into a trap), the buffer's count is
    /// a constant the guard can compare against, the index is a signed integer computed
    /// without memory, a call, a branch or a trap, and the element type is the
    /// lane's own. The index being pure is what lets the reads move together: no
    /// lane's evaluation can change what another reads, or abort before another
    /// lane's bounds guard runs.
    pub fn gather_lanes(&self) -> Option<GatherLanes> {
        let HirExprKind::Call(call) = &self.kind else {
            return None;
        };

        let HirCallTarget::VectorBuiltin { shape, op } = &call.target else {
            return None;
        };

        if *op != VectorOp::LiteralConstruct || call.args.len() != shape.lanes as usize {
            return None;
        }

        let reads = call
            .args
            .iter()
            .map(|lane| lane.guarded_lane_read(*shape))
            .collect::<Option<Vec<_>>>()?;
        let first = reads.first()?;
        let reads_the_first_buffer = |read: &LaneRead<'_>| {
            read.binding == first.binding && read.element_count == first.element_count
        };

        if !reads.iter().all(reads_the_first_buffer) {
            return None;
        }

        Some(GatherLanes {
            // The lanes are replaced wholesale, so these copies carry the only
            // live ids of the nodes they stand for.
            buffer: (*first.access.receiver).clone(),
            indices: reads
                .iter()
                .map(|read| (*read.access.idx).clone())
                .collect(),
            element_count: first.element_count,
        })
    }

    /// This lane as a guarded, side-effect-free read of one element, in the
    /// element type of `shape`.
    fn guarded_lane_read(&self, shape: VectorShape) -> Option<LaneRead<'_>> {
        let HirExprKind::Index(access) = &self.kind else {
            return None;
        };

        let element = shape.elem.to_hir_type();
        let guarded = match access.check.value {
            BoundsCheckPolicy::Checked | BoundsCheckPolicy::Elided => true,
            BoundsCheckPolicy::Waived => false,
        };

        let element_count = match access.len_source {
            HirLenSource::Const(count) => u32::try_from(count).ok().and_then(NonZeroU32::new),
            HirLenSource::Header | HirLenSource::Unknown => None,
        };

        let reads_the_lane_type = self.ty == element
            && access
                .receiver
                .ty
                .peel_indexable()
                .is_some_and(|e| *e == element);
        let signed_index = matches!(
            access.idx.ty,
            HirType::I8 | HirType::I16 | HirType::I32 | HirType::I64
        );

        if !guarded || !reads_the_lane_type || !signed_index || !access.idx.can_be_discarded() {
            return None;
        }

        Some(LaneRead {
            binding: Binding::named_by(&access.receiver)?,
            access,
            element_count: element_count?,
        })
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;

    use super::*;
    use crate::expr::{HirArithBinary, HirCallExpr};
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::ops::ArithOp;
    use axle_hir_core::stamp::{PassId, Reason, Stamped};
    use axle_hir_core::ty::ArraySize;
    use axle_hir_core::vector::VectorElem;
    use axle_hir_core::verdict::{AccessBytes, IndexSignedness};

    const LANES: u32 = 4;
    const BUFFER_ELEMENTS: u64 = 16;

    fn shape() -> VectorShape {
        VectorShape::new(VectorElem::U32, LANES)
    }

    fn expr(ty: HirType, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, kind)
    }

    fn table_type() -> HirType {
        HirType::Array {
            elem: Box::new(HirType::U32),
            size: ArraySize::Static(BUFFER_ELEMENTS),
        }
    }

    fn table(local: u32) -> HirExpr {
        expr(table_type(), HirExprKind::Local(LocalId::new(local)))
    }

    fn index(local: u32, at: i128, check: BoundsCheckPolicy, len: HirLenSource) -> HirExpr {
        expr(
            HirType::U32,
            HirExprKind::Index(HirIndexExpr {
                receiver: Box::new(table(local)),
                idx: Box::new(expr(HirType::I32, HirExprKind::IntLiteral(at))),
                idx_signedness: IndexSignedness::default(),
                check: Stamped::new(check, PassId::Lowering, Reason::Conservative),
                len_source: len,
                bytes: AccessBytes::default(),
            }),
        )
    }

    fn checked_read(local: u32, at: i128) -> HirExpr {
        index(
            local,
            at,
            BoundsCheckPolicy::Checked,
            HirLenSource::Const(BUFFER_ELEMENTS),
        )
    }

    fn list(lanes: Vec<HirExpr>) -> HirExpr {
        expr(
            shape().vec(),
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::VectorBuiltin {
                    shape: shape(),
                    op: VectorOp::LiteralConstruct,
                },
                args: lanes,
                callee_span: Span::dummy(),
                effect: Default::default(),
            }),
        )
    }

    fn reads_of(local: u32) -> Vec<HirExpr> {
        (0..i128::from(LANES))
            .map(|at| checked_read(local, at))
            .collect()
    }

    #[test]
    fn test_gather_lanes_of_one_buffer_answers_its_indexes_and_count() {
        let gather = list(reads_of(1)).gather_lanes().expect("a gather");
        assert_eq!(gather.indices.len(), LANES as usize);
        assert_eq!(u64::from(gather.element_count.get()), BUFFER_ELEMENTS);
        assert!(matches!(gather.buffer.kind, HirExprKind::Local(id) if id == LocalId::new(1)));
    }

    #[test]
    fn test_gather_lanes_refuses_two_different_buffers() {
        let mut lanes = reads_of(1);
        lanes[2] = checked_read(2, 2);
        assert!(list(lanes).gather_lanes().is_none());
    }

    #[test]
    fn test_gather_lanes_refuses_a_lane_that_is_not_a_read() {
        let mut lanes = reads_of(1);
        lanes[3] = expr(HirType::U32, HirExprKind::IntLiteral(7));
        assert!(list(lanes).gather_lanes().is_none());
    }

    #[test]
    fn test_gather_lanes_refuses_an_index_with_an_effect_between_the_reads() {
        let mut lanes = reads_of(1);
        let effectful = expr(
            HirType::I32,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(axle_hir_core::ids::FunctionId::new(0)),
                args: Vec::new(),
                callee_span: Span::dummy(),
                effect: Default::default(),
            }),
        );
        if let HirExprKind::Index(access) = &mut lanes[1].kind {
            *access.idx = effectful;
        }
        assert!(list(lanes).gather_lanes().is_none());
    }

    #[test]
    fn test_gather_lanes_refuses_an_index_that_can_abort() {
        let mut lanes = reads_of(1);
        let dividing = expr(
            HirType::I32,
            HirExprKind::ArithBinary(HirArithBinary {
                op: ArithOp::Div,
                lhs: Box::new(expr(HirType::I32, HirExprKind::IntLiteral(8))),
                rhs: Box::new(expr(HirType::I32, HirExprKind::Param(ParamId::new(0)))),
                unified_ty: HirType::I32,
                signedness: Default::default(),
                div: None,
                exactness: Default::default(),
            }),
        );
        if let HirExprKind::Index(access) = &mut lanes[1].kind {
            *access.idx = dividing;
        }
        assert!(list(lanes).gather_lanes().is_none());
    }

    /// The premise that lets the reads move together: an index that reads
    /// memory could observe what another lane's read observed, so the list
    /// stays as written. Without this gate the gather would reorder a read
    /// behind another lane's guard/read.
    #[test]
    fn test_gather_lanes_refuses_an_index_that_reads_memory() {
        let mut lanes = reads_of(1);
        let dependent = expr(
            HirType::I32,
            HirExprKind::Index(HirIndexExpr {
                receiver: Box::new(table(1)),
                idx: Box::new(expr(HirType::I32, HirExprKind::IntLiteral(0))),
                idx_signedness: IndexSignedness::default(),
                check: Stamped::new(
                    BoundsCheckPolicy::Checked,
                    PassId::Lowering,
                    Reason::Conservative,
                ),
                len_source: HirLenSource::Const(BUFFER_ELEMENTS),
                bytes: AccessBytes::default(),
            }),
        );
        let HirExprKind::Index(access) = &mut lanes[1].kind else {
            panic!("a lane of the fixture is an indexed read");
        };
        *access.idx = dependent;
        assert!(list(lanes).gather_lanes().is_none());
    }

    /// Every lane's guard compares against the one count the call carries. Two
    /// lanes stamped against different counts cannot share it: taking either
    /// would guard the other against the wrong length and read past its buffer.
    #[test]
    fn test_gather_lanes_refuses_lanes_that_disagree_on_the_buffer_count() {
        let mut lanes = reads_of(1);
        lanes[2] = index(
            1,
            2,
            BoundsCheckPolicy::Checked,
            HirLenSource::Const(BUFFER_ELEMENTS / 2),
        );
        assert!(list(lanes).gather_lanes().is_none());
    }

    #[test]
    fn test_gather_lanes_refuses_a_waived_guard_and_an_uncounted_buffer() {
        let mut waived = reads_of(1);
        waived[0] = index(
            1,
            0,
            BoundsCheckPolicy::Waived,
            HirLenSource::Const(BUFFER_ELEMENTS),
        );
        assert!(list(waived).gather_lanes().is_none());

        let mut headered = reads_of(1);
        headered[0] = index(1, 0, BoundsCheckPolicy::Checked, HirLenSource::Header);
        assert!(list(headered).gather_lanes().is_none());
    }

    #[test]
    fn test_gather_lanes_refuses_a_list_with_fewer_lanes_than_its_shape() {
        let mut lanes = reads_of(1);
        lanes.pop();
        assert!(list(lanes).gather_lanes().is_none());
    }
}
