//! Scope-exit teardown of a `T[N]` local whose elements are structs holding
//! storage.
//!
//! Entry: a binding the element-ownership proof named the only route to what
//! its slots hold. Exit: one `StackDtor` per slot, each handed that slot's
//! address.
//!
//! The array is laid out in the frame, so there is no buffer to free
//! and no length header to walk: the count is the type's, and the releases are
//! as many as the literal that filled it wrote elements.

use axle_diagnostics::Span;
use axle_hir_core::ids::LocalId;
use axle_hir_core::stamp::Stamped;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{AccessBytes, BoundsCheckPolicy, HirLenSource, IndexSignedness};

use axle_hir::build::NodeBuilder;
use axle_hir::expr::{HirExpr, HirExprKind, HirIndexExpr};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

use super::walker::Walker;
use crate::hir_passes::memory::drop_insertion::elements::slot_shapes::InlineValueElements;

impl Walker<'_> {
    /// The struct elements `ty` lays out in the frame, when each owes a
    /// teardown.
    pub(in super::super) fn inline_value_elements(
        &self,
        ty: &HirType,
    ) -> Option<InlineValueElements> {
        InlineValueElements::of(ty, self.tables.destructors, self.tables.types)
    }

    /// One statement running every slot's destructor, first slot first.
    pub(in super::super) fn inline_elements_teardown(
        &mut self,
        local: LocalId,
        array_ty: &HirType,
        elements: InlineValueElements,
        span: Span,
    ) -> HirStmt {
        let releases = (0..elements.count)
            .map(|slot| self.slot_teardown(local, array_ty, elements, slot, span))
            .collect();
        let block = HirExprKind::Block(Box::new(HirBlock::new(releases, span)));
        let teardown = self.build_expr(span, HirType::Unit, block);
        HirStmt::new(HirStmtKind::Expression(teardown), span)
    }

    /// `StackDtor` over the address of `local[slot]`.
    fn slot_teardown(
        &mut self,
        local: LocalId,
        array_ty: &HirType,
        elements: InlineValueElements,
        slot: u64,
        span: Span,
    ) -> HirStmt {
        let element_ty = HirType::User(elements.struct_id);
        let receiver = self.build_expr(span, array_ty.clone(), HirExprKind::Local(local));
        let idx = self.build_expr(
            span,
            HirType::I64,
            HirExprKind::IntLiteral(i128::from(slot)),
        );
        let place = HirExprKind::Index(HirIndexExpr {
            receiver: Box::new(receiver),
            idx: Box::new(idx),
            idx_signedness: IndexSignedness::KnownNonNeg,
            check: Stamped::conservative(BoundsCheckPolicy::Checked),
            len_source: HirLenSource::Const(elements.count),
            bytes: AccessBytes::default(),
        });
        let element: HirExpr = self.build_expr(span, element_ty.clone(), place);
        let ptr = self.build_expr(
            span,
            HirType::HeapOwned(Box::new(element_ty)),
            HirExprKind::AddrOf(Box::new(element)),
        );
        HirStmt::new(
            HirStmtKind::StackDtor {
                class: elements.struct_id,
                ptr,
            },
            span,
        )
    }
}
