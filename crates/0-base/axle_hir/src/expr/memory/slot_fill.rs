//! What a value stored into an array slot (or the field that holds a buffer)
//! hands that slot, read through the wrappers that do not change the storage.
//!
//! The element analyses ask one family of questions: may the slot take this
//! value over because nothing else owns it? They differ in what each is willing
//! to trust (a clean temporary, an `own` parameter, a callee's verdict), never
//! in which expression kinds can be fresh. This projection fixes the second
//! half once, as an exhaustive map from [`StorageOrigin`]; each analysis keeps
//! its own oracle for the first half and matches on [`SlotFill`], so no reader
//! re-matches `HirExprKind` to decide what a stored value is.

use axle_hir_core::ids::{LocalId, ParamId};

use crate::expr::{HirCallExpr, HirExpr, StorageOrigin};

/// What a stored value hands the slot it is written into.
#[derive(Clone, Copy, Debug)]
pub enum SlotFill<'e> {
    /// An object allocated right here (heap, stack, arena or shared): the slot
    /// is its first and only holder.
    NewObject,
    /// `null`: the store only empties the slot.
    Null,
    /// A struct literal, judged by what its fields hold. The node is the one
    /// read through the wrappers, the one a field-by-field judge needs.
    StructLiteral(&'e HirExpr),
    /// A call: fresh only when its callee hands the result over.
    Call(&'e HirCallExpr),
    /// A read of a local: fresh only when that local is a clean temporary.
    LocalRead(LocalId),
    /// A read of a parameter: fresh only when the parameter is taken by `own`.
    ParamRead(ParamId),
    /// `new T[n]`: a zeroed buffer, its slots null until written.
    ZeroedBuffer,
    /// An array literal, whose slots are exactly these elements.
    ArrayLiteral(&'e [HirExpr]),
    /// An awaited result or join: fresh only when every child hands over.
    Awaited,
    /// Anything else: an existing place, a scalar, a concatenation, a repeat, a
    /// launch, a counted or environment value. A slot cannot take it over.
    Other,
}

impl HirExpr {
    /// What `self`, past the casts, blocks and address wrappers that keep its
    /// storage, hands the slot it is stored into.
    pub fn slot_fill(&self) -> SlotFill<'_> {
        let value = self.peel_transparent();
        match value.storage_origin() {
            StorageOrigin::Object(_) | StorageOrigin::FrameObject | StorageOrigin::SharedObject => {
                SlotFill::NewObject
            }
            StorageOrigin::Null => SlotFill::Null,
            StorageOrigin::StructLiteral(_) => SlotFill::StructLiteral(value),
            StorageOrigin::Call(call) => SlotFill::Call(call),
            StorageOrigin::LocalRead(local) => SlotFill::LocalRead(local),
            StorageOrigin::ParamRead(param) => SlotFill::ParamRead(param),
            StorageOrigin::ZeroedBuffer => SlotFill::ZeroedBuffer,
            StorageOrigin::ArrayLiteral(elements) => SlotFill::ArrayLiteral(elements),
            StorageOrigin::Awaited => SlotFill::Awaited,
            StorageOrigin::ShareOfOwned
            | StorageOrigin::Environment
            | StorageOrigin::ArrayRepeat
            | StorageOrigin::ArrayConcat
            | StorageOrigin::StringConcat
            | StorageOrigin::Launch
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
            | StorageOrigin::NoStorage => SlotFill::Other,
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId, ParamId};
    use axle_hir_core::ty::HirType;

    use super::SlotFill;
    use crate::expr::{HirExpr, HirExprKind};

    fn expr(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I64, kind)
    }

    #[test]
    fn test_slot_fill_null_and_reads_name_their_kind() {
        let null = expr(HirExprKind::NullLiteral);
        assert!(matches!(null.slot_fill(), SlotFill::Null));
        let local = expr(HirExprKind::Local(LocalId::new(2)));
        assert!(matches!(
            local.slot_fill(),
            SlotFill::LocalRead(id) if id == LocalId::new(2)
        ));
        let param = expr(HirExprKind::Param(ParamId::new(1)));
        assert!(matches!(
            param.slot_fill(),
            SlotFill::ParamRead(id) if id == ParamId::new(1)
        ));
    }

    #[test]
    fn test_slot_fill_array_literal_carries_its_elements() {
        let literal = expr(HirExprKind::ArrayInit(vec![expr(HirExprKind::NullLiteral)]));
        let SlotFill::ArrayLiteral(elements) = literal.slot_fill() else {
            panic!("an array literal must read as one");
        };
        assert_eq!(elements.len(), 1);
    }

    #[test]
    fn test_slot_fill_a_scalar_cannot_be_taken_over() {
        let scalar = expr(HirExprKind::IntLiteral(1));
        assert!(matches!(scalar.slot_fill(), SlotFill::Other));
    }

    #[test]
    fn test_slot_fill_reads_through_a_value_block() {
        use crate::stmt::HirBlock;
        let block = HirBlock {
            result: Some(Box::new(expr(HirExprKind::NullLiteral))),
            ..Default::default()
        };
        let wrapped = expr(HirExprKind::Block(Box::new(block)));
        assert!(matches!(wrapped.slot_fill(), SlotFill::Null));
    }
}
