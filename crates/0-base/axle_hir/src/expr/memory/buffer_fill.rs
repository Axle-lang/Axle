//! Where the buffer an array binding receives comes from, read through the wrappers
//! that do not change the storage.
//!
//! Two proofs ask it, before they judge the slots: a local that receives the buffer,
//! and a field a whole array is stored into. They differ in which source each
//! trusts, never in what the expression is, so [`BufferFill`] says the second once,
//! as an exhaustive map from [`StorageOrigin`].

use axle_hir_core::ids::{LocalId, ParamId};

use crate::expr::{HirExpr, StorageOrigin};

/// The source of a buffer.
#[derive(Clone, Copy, Debug)]
pub enum BufferFill<'e> {
    /// `new T[n]`: its slots are null until written.
    Zeroed,
    /// An array literal, whose slots are exactly these elements.
    Literal(&'e [HirExpr]),
    /// A read of a local.
    LocalRead(LocalId),
    /// A read of a parameter.
    ParamRead(ParamId),
    /// An awaited result or join, whose slots the tasks filled.
    Awaited,
    /// Anything else. A repeat writes one object into every slot and a
    /// concatenation copies the slots of two arrays, so neither fills a buffer whose
    /// slots are its own.
    Other,
}

impl HirExpr {
    /// The source of the buffer `self` is, past the casts, blocks and address
    /// wrappers around it.
    pub fn buffer_fill(&self) -> BufferFill<'_> {
        match self.peel_transparent().storage_origin() {
            StorageOrigin::ZeroedBuffer => BufferFill::Zeroed,
            StorageOrigin::ArrayLiteral(elements) => BufferFill::Literal(elements),
            StorageOrigin::LocalRead(local) => BufferFill::LocalRead(local),
            StorageOrigin::ParamRead(param) => BufferFill::ParamRead(param),
            StorageOrigin::Awaited => BufferFill::Awaited,
            StorageOrigin::Object(_)
            | StorageOrigin::FrameObject
            | StorageOrigin::SharedObject
            | StorageOrigin::Null
            | StorageOrigin::StructLiteral(_)
            | StorageOrigin::Call(_)
            | StorageOrigin::ShareOfOwned
            | StorageOrigin::Environment
            | StorageOrigin::ArrayRepeat
            | StorageOrigin::ArrayConcat
            | StorageOrigin::StringConcat
            | StorageOrigin::Launch
            | StorageOrigin::ThreadHandle
            | StorageOrigin::EnumLiteral(_)
            | StorageOrigin::TupleLiteral
            | StorageOrigin::Block(_)
            | StorageOrigin::Branch
            | StorageOrigin::Cast
            | StorageOrigin::StringLiteral
            | StorageOrigin::Projection
            | StorageOrigin::Unshared
            | StorageOrigin::WeakShare
            | StorageOrigin::OtherRead
            | StorageOrigin::NoStorage => BufferFill::Other,
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId, ParamId};
    use axle_hir_core::ty::HirType;

    use super::BufferFill;
    use crate::expr::{HirExpr, HirExprKind};
    use crate::stmt::HirBlock;

    fn expr(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I64, kind)
    }

    #[test]
    fn test_buffer_fill_a_read_names_what_it_reads() {
        const LOCAL: LocalId = LocalId::new(2);
        const PARAM: ParamId = ParamId::new(1);
        let local = expr(HirExprKind::Local(LOCAL));
        let param = expr(HirExprKind::Param(PARAM));
        assert!(matches!(local.buffer_fill(), BufferFill::LocalRead(LOCAL)));
        assert!(matches!(param.buffer_fill(), BufferFill::ParamRead(PARAM)));
    }

    #[test]
    fn test_buffer_fill_an_array_literal_carries_its_elements() {
        let literal = expr(HirExprKind::ArrayInit(vec![expr(HirExprKind::NullLiteral)]));
        let BufferFill::Literal(elements) = literal.buffer_fill() else {
            panic!("an array literal must read as one");
        };
        assert_eq!(elements.len(), 1);
    }

    #[test]
    fn test_buffer_fill_null_and_a_scalar_fill_no_buffer() {
        for kind in [HirExprKind::NullLiteral, HirExprKind::IntLiteral(1)] {
            assert!(matches!(expr(kind).buffer_fill(), BufferFill::Other));
        }
    }

    #[test]
    fn test_buffer_fill_reads_through_a_value_block() {
        let block = HirBlock {
            result: Some(Box::new(expr(HirExprKind::ArrayInit(Vec::new())))),
            ..Default::default()
        };
        let wrapped = expr(HirExprKind::Block(Box::new(block)));
        assert!(matches!(wrapped.buffer_fill(), BufferFill::Literal([])));
    }
}
