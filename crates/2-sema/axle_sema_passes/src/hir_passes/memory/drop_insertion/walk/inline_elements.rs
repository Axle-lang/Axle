//! Scope-exit teardown of a `T[N]` local whose elements owe a release.
//!
//! ```text
//!  let a = [new Node(7), make()];        a : Node[2], two pointers in the frame
//!  …
//!  ReclaimSlot(a[0]); ReclaimSlot(a[1]);   at every exit of the scope of `a`
//! ```
//!
//! Entry: a binding the element-ownership proof named the only route to what
//! its slots hold. Exit: one `ReclaimSlot` per slot, the release a store into that
//! slot would give what it displaces.
//!
//! The array is laid out in the frame, so there is no buffer to free
//! and no length header to walk: the count is the type's, and the releases are
//! as many as the literal that filled it wrote elements.
//!
//! ```text
//!  what the binding is              its slots
//!  proven the only holder           released at every exit
//!  a copy, `let b = a`              left to `a`, whose slots name the same objects
//!  anything else                    left, with a line in the decision journal
//! ```

use axle_diagnostics::Span;
use axle_hir_core::ids::LocalId;
use axle_hir_core::stamp::Stamped;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{AccessBytes, BoundsCheckPolicy, HirLenSource, IndexSignedness};

use axle_hir::build::NodeBuilder;
use axle_hir::expr::{HirExpr, HirExprKind, HirIndexExpr};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirVariableDecl};

use axle_sema_decisions::{Blocker, Outcome};

use super::walker::Walker;
use crate::hir_passes::memory::drop_insertion::decision::journal::{
    note_name_release, ReleaseSite,
};
use crate::hir_passes::memory::drop_insertion::elements::slot_shapes::InlineElements;
use crate::hir_passes::memory::drop_insertion::ledger::release::ReleasePlan;

impl Walker<'_> {
    /// The elements `ty` lays out in the frame, when each owes a release.
    pub(in super::super) fn inline_elements(&self, ty: &HirType) -> Option<InlineElements> {
        InlineElements::of(ty, &self.tables.slots())
    }

    /// File the release of the slots of `decl`, a `T[N]` whose elements owe one.
    ///
    /// The proof is the acquisition: the literal that filled the slots has no
    /// backing of its own to derive one from.
    pub(super) fn file_inline_elements(&mut self, decl: &HirVariableDecl) {
        let copied = decl.init.as_ref().and_then(HirExpr::peel_to_local);
        match (self.sole_object_owners.contains(&decl.local), copied) {
            (true, None) => self.file_release_acquired(decl.local, ReleasePlan::ByType),
            (true, Some(_)) => {}
            (false, _) => note_name_release(
                ReleaseSite::Function(self.function),
                Outcome::Declined(Blocker::SlotMayHaveAnotherOwner),
                format_args!("`{}` leaves what its slots hold", decl.name),
            ),
        }
    }

    /// One statement releasing every slot, first slot first.
    pub(in super::super) fn inline_elements_teardown(
        &mut self,
        local: LocalId,
        array_ty: &HirType,
        elements: &InlineElements,
        span: Span,
    ) -> HirStmt {
        let releases = (0..elements.count)
            .map(|slot| {
                let release = HirStmtKind::ReclaimSlot {
                    place: self.inline_slot(local, array_ty, elements, slot, span),
                    cleanup: elements.release.clone(),
                };
                HirStmt::new(release, span)
            })
            .collect();
        let block = HirExprKind::Block(Box::new(HirBlock::new(releases, span)));
        let teardown = self.build_expr(span, HirType::Unit, block);
        HirStmt::new(HirStmtKind::Expression(teardown), span)
    }

    /// `local[slot]`.
    fn inline_slot(
        &mut self,
        local: LocalId,
        array_ty: &HirType,
        elements: &InlineElements,
        slot: u64,
        span: Span,
    ) -> HirExpr {
        let receiver = self.build_expr(span, array_ty.clone(), HirExprKind::Local(local));
        let idx = HirExprKind::IntLiteral(i128::from(slot));
        let idx = self.build_expr(span, HirType::I64, idx);
        let read = HirExprKind::Index(HirIndexExpr {
            receiver: Box::new(receiver),
            idx: Box::new(idx),
            idx_signedness: IndexSignedness::KnownNonNeg,
            check: Stamped::conservative(BoundsCheckPolicy::Checked),
            len_source: HirLenSource::Const(elements.count),
            bytes: AccessBytes::default(),
        });
        self.build_expr(span, elements.element.clone(), read)
    }
}
