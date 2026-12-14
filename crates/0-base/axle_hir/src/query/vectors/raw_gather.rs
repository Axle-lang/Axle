//! Which literal vector lists are a gather over raw addresses: every lane a call
//! to a raw reader of the list's element.
//!
//! The shape is `axle_hir`'s to classify; the rewrite that builds the
//! [`VectorOp::GatherAddresses`] from it is a sema pass. Entry: any expression,
//! and the [`RawReaders`] table of the program it sits in. Exit: the address of
//! each lane, in lane order, or `None` — the list stays as written.
//!
//! Which way the refusals run: every gate declines. A list left as it is
//! evaluates its lanes one by one and is always correct, while a gather minted
//! over a lane whose address could depend on what an earlier lane did would
//! change what the program observes.

use axle_hir_core::ty::HirType;
use axle_hir_core::vector::{VectorElem, VectorOp};

use super::raw_reader::RawReaders;
use crate::expr::{HirCallTarget, HirExpr, HirExprKind};

impl HirExpr {
    /// The address of each lane of this expression when it is a literal vector
    /// list of exactly the shape's lanes, each lane a call to a reader of the
    /// shape's element, with `readers` naming the readers.
    ///
    /// A lane qualifies when its address is an `i64` that reads no memory, calls
    /// nothing and cannot trap ([`HirExpr::can_be_discarded`]): no lane's
    /// evaluation can then change what another lane's address is or reads, so the
    /// reads may be issued together, and moving every address computation ahead
    /// of the first read changes no fault.
    pub fn raw_gather_addresses(&self, readers: &RawReaders) -> Option<Vec<HirExpr>> {
        let HirExprKind::Call(call) = &self.kind else {
            return None;
        };

        let HirCallTarget::VectorBuiltin { shape, op } = &call.target else {
            return None;
        };

        if *op != VectorOp::LiteralConstruct || call.args.len() != shape.lanes as usize {
            return None;
        }
        call.args
            .iter()
            .map(|lane| lane.raw_read_address(readers, shape.elem).cloned())
            .collect()
    }

    /// The address this lane reads `element` at, when it is a call to a reader of
    /// `element` with one such address.
    fn raw_read_address(&self, readers: &RawReaders, element: VectorElem) -> Option<&HirExpr> {
        let HirExprKind::Call(call) = &self.kind else {
            return None;
        };

        let HirCallTarget::Function(callee) = &call.target else {
            return None;
        };

        let [address] = call.args.as_slice() else {
            return None;
        };

        let reads_the_element =
            readers.element_read_by(*callee) == Some(element) && self.ty == element.to_hir_type();
        let plain_address = address.ty == HirType::I64 && address.can_be_discarded();

        (reads_the_element && plain_address).then_some(address)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use axle_diagnostics::Span;

    use super::*;
    use crate::expr::HirCallExpr;
    use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId};
    use axle_hir_core::vector::VectorShape;

    const LANES: u32 = 4;
    const READER: u32 = 7;
    const OTHER_READER: u32 = 8;
    const OPAQUE: u32 = 9;

    fn shape() -> VectorShape {
        VectorShape::new(VectorElem::U32, LANES)
    }

    fn expr(ty: HirType, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, kind)
    }

    fn call_of(target: HirCallTarget, ty: HirType, args: Vec<HirExpr>) -> HirExpr {
        expr(
            ty,
            HirExprKind::Call(HirCallExpr {
                target,
                args,
                callee_span: Span::dummy(),
                effect: Default::default(),
            }),
        )
    }

    fn address(local: u32) -> HirExpr {
        expr(HirType::I64, HirExprKind::Local(LocalId::new(local)))
    }

    fn read_at(callee: u32, at: HirExpr) -> HirExpr {
        call_of(
            HirCallTarget::Function(FunctionId::new(callee)),
            HirType::U32,
            vec![at],
        )
    }

    fn list(lanes: Vec<HirExpr>) -> HirExpr {
        call_of(
            HirCallTarget::VectorBuiltin {
                shape: shape(),
                op: VectorOp::LiteralConstruct,
            },
            shape().vec(),
            lanes,
        )
    }

    fn reads() -> Vec<HirExpr> {
        (0..LANES)
            .map(|lane| read_at(READER, address(lane)))
            .collect()
    }

    fn readers() -> RawReaders {
        let elements = HashMap::from([
            (FunctionId::new(READER), VectorElem::U32),
            (FunctionId::new(OTHER_READER), VectorElem::I32),
        ]);
        RawReaders { elements }
    }

    #[test]
    fn test_raw_gather_addresses_of_one_reader_answers_each_lane_address() {
        let addresses = list(reads())
            .raw_gather_addresses(&readers())
            .expect("a raw gather");
        assert_eq!(addresses.len(), LANES as usize);
        for (lane, at) in addresses.iter().enumerate() {
            assert!(matches!(at.kind, HirExprKind::Local(id) if id == LocalId::new(lane as u32)));
        }
    }

    #[test]
    fn test_raw_gather_addresses_refuses_an_address_that_calls_a_function() {
        let mut lanes = reads();
        lanes[2] = read_at(
            READER,
            call_of(
                HirCallTarget::Function(FunctionId::new(OPAQUE)),
                HirType::I64,
                Vec::new(),
            ),
        );
        assert!(list(lanes).raw_gather_addresses(&readers()).is_none());
    }

    #[test]
    fn test_raw_gather_addresses_refuses_an_address_that_is_an_earlier_lane() {
        let mut lanes = reads();
        let earlier = read_at(READER, address(0));
        lanes[1] = read_at(READER, earlier);
        assert!(list(lanes).raw_gather_addresses(&readers()).is_none());
    }

    #[test]
    fn test_raw_gather_addresses_refuses_a_lane_that_is_not_a_read() {
        let mut lanes = reads();
        lanes[3] = expr(HirType::U32, HirExprKind::IntLiteral(7));
        assert!(list(lanes).raw_gather_addresses(&readers()).is_none());
    }

    #[test]
    fn test_raw_gather_addresses_refuses_a_callee_that_is_not_a_reader() {
        let mut lanes = reads();
        lanes[1] = read_at(OPAQUE, address(1));
        assert!(list(lanes).raw_gather_addresses(&readers()).is_none());
    }

    #[test]
    fn test_raw_gather_addresses_refuses_readers_of_another_element() {
        let mut lanes = reads();
        lanes[0] = read_at(OTHER_READER, address(0));
        assert!(list(lanes).raw_gather_addresses(&readers()).is_none());
    }

    #[test]
    fn test_raw_gather_addresses_refuses_an_address_that_is_not_an_i64() {
        let mut lanes = reads();
        lanes[2] = read_at(
            READER,
            expr(HirType::I32, HirExprKind::Local(LocalId::new(2))),
        );
        assert!(list(lanes).raw_gather_addresses(&readers()).is_none());
    }

    #[test]
    fn test_raw_gather_addresses_refuses_an_address_that_reads_memory() {
        let mut lanes = reads();
        let read = expr(
            HirType::I64,
            HirExprKind::Deref(Box::new(expr(
                HirType::Ptr(Some(Box::new(HirType::I64))),
                HirExprKind::Local(LocalId::new(3)),
            ))),
        );
        lanes[1] = read_at(READER, read);
        assert!(list(lanes).raw_gather_addresses(&readers()).is_none());
    }

    #[test]
    fn test_raw_gather_addresses_refuses_a_list_with_fewer_lanes_than_its_shape() {
        let mut lanes = reads();
        lanes.pop();
        assert!(list(lanes).raw_gather_addresses(&readers()).is_none());
    }
}
