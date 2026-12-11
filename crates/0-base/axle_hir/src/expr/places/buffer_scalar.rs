//! A scalar read or written through a buffer: `b[k]`, `b.length`, `b[k] = v`.
//!
//! The buffer's address is used and dropped inside the expression, so no view
//! of it is left to dangle, and the buffer stays where it is held. Two element
//! proofs ask this of a buffer held in an array's slot (`arr[i][k]`): the
//! disqualifier of a candidate's per-slot teardown, and the reclaim of a slot.
//! The shape is answered here; what holds the buffer is each proof's own
//! question.

use axle_hir_core::ty::HirType;

use crate::expr::{HirExpr, HirExprKind, HirLValue};

/// The buffer a scalar is read or written through, and the index into it.
#[derive(Debug, Clone, Copy)]
pub struct BufferScalar<'e> {
    /// The expression that yields the buffer.
    pub buffer: &'e HirExpr,
    /// The index into the buffer; `None` for its length.
    pub index: Option<&'e HirExpr>,
}

impl HirExpr {
    /// The buffer this expression reads a scalar through: `b[k]` or `b.length`
    /// whose value carries no storage.
    pub fn scalar_read_through_buffer(&self) -> Option<BufferScalar<'_>> {
        if self.ty.can_carry_storage() {
            return None;
        }
        if let HirExprKind::Index(index) = &self.kind {
            return Some(BufferScalar {
                buffer: &index.receiver,
                index: Some(&index.idx),
            });
        }
        if let HirExprKind::ArrayLen(len) = &self.kind {
            return Some(BufferScalar {
                buffer: &len.receiver,
                index: None,
            });
        }
        None
    }
}

impl HirLValue {
    /// The buffer this store writes a scalar into: `b[k] = v` whose element
    /// carries no storage. The buffer stays in place; one of its scalars
    /// changes.
    pub fn scalar_write_into_buffer(&self) -> Option<BufferScalar<'_>> {
        let HirLValue::Index { receiver, idx, .. } = self else {
            return None;
        };
        let holds_storage = receiver
            .ty
            .array_element()
            .is_none_or(HirType::can_carry_storage);
        if holds_storage {
            return None;
        }
        Some(BufferScalar {
            buffer: receiver,
            index: Some(idx),
        })
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId};
    use axle_hir_core::ty::ArraySize;
    use axle_hir_core::verdict::{AccessBytes, HirLenSource};

    use super::*;
    use crate::expr::{HirArrayLen, HirIndexExpr};

    fn expr(ty: HirType, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, kind)
    }

    fn dynamic_array() -> HirType {
        HirType::Array {
            elem: Box::new(HirType::I64),
            size: ArraySize::Dynamic,
        }
    }

    fn buffer() -> HirExpr {
        expr(dynamic_array(), HirExprKind::Local(LocalId::new(1)))
    }

    fn index() -> HirExpr {
        expr(HirType::I64, HirExprKind::IntLiteral(0.into()))
    }

    /// `buffer()[0]`, typed `ty`.
    fn element(ty: HirType) -> HirExpr {
        expr(
            ty,
            HirExprKind::Index(HirIndexExpr {
                receiver: Box::new(buffer()),
                idx: Box::new(index()),
                idx_signedness: Default::default(),
                check: Default::default(),
                len_source: HirLenSource::Unknown,
                bytes: AccessBytes::default(),
            }),
        )
    }

    #[test]
    fn test_scalar_read_through_buffer_of_an_element_read_names_the_buffer() {
        let read = element(HirType::I64);
        let through = read
            .scalar_read_through_buffer()
            .expect("a scalar element read is one");
        assert!(through.index.is_some());
    }

    #[test]
    fn test_scalar_read_through_buffer_of_a_length_has_no_index() {
        let len = expr(
            HirType::I64,
            HirExprKind::ArrayLen(HirArrayLen {
                receiver: Box::new(buffer()),
                len_source: HirLenSource::Unknown,
            }),
        );
        let through = len
            .scalar_read_through_buffer()
            .expect("a length read is one");
        assert!(through.index.is_none());
    }

    #[test]
    fn test_scalar_read_through_buffer_of_a_storage_value_is_none() {
        let nested = element(dynamic_array());
        assert!(nested.scalar_read_through_buffer().is_none());
    }
}
