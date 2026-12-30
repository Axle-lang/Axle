//! Scope-exit teardown of a `T[N]` local whose elements owe a release.
//!
//! ```text
//!  let a = [new Node(7), make()];        a : Node[2], two pointers in the frame
//!  …
//!  ReclaimSlot(a[0]); ReclaimSlot(a[1]);   at every exit of the scope of `a`
//! ```
//!
//! Entry: a binding the element-ownership proof named the only route to what
//! its slots hold. Exit: the release is filed; `walk::emit_dec` writes one
//! `ReclaimSlot` per slot, the release a store into that slot would give what it
//! displaces.
//!
//! The array is laid out in the frame, so there is no buffer to free
//! and no length header to walk: the count is the type's, and the releases are
//! as many as the literal that filled it wrote elements. A slot that is a row in turn
//! gives the releases of its own slots.
//!
//! ```text
//!  what the binding is              its slots
//!  proven the only holder           released at every exit
//!  a copy, `let b = a`,             left to `a`, or to `a` and `d`, whose slots name the
//!  `let b = c ? a : d`              same objects
//!  anything else                    left, with a line in the decision journal
//! ```

use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::InlineSlots;

use axle_hir::expr::HirExpr;
use axle_hir::stmt::HirVariableDecl;

use super::walker::Walker;
use crate::hir_passes::memory::drop_insertion::elements::array_aliases::arrays_named_by;
use crate::hir_passes::memory::drop_insertion::ledger::release::ReleasePlan;

impl Walker<'_> {
    /// The slots `ty` lays out in the frame, when each owes a release.
    pub(in super::super) fn inline_elements(&self, ty: &HirType) -> Option<InlineSlots> {
        self.tables.slots().frame_slots(ty)
    }

    /// File the release of the slots of `decl`, a `T[N]` whose elements owe one.
    ///
    /// The proof is the acquisition: the literal that filled the slots has no
    /// backing of its own to derive one from.
    pub(super) fn file_inline_elements(&mut self, decl: &HirVariableDecl) {
        if !self.sole_object_owners.contains(&decl.local) {
            self.slots_left.insert(decl.local);
            return;
        }
        let is_a_copy = decl
            .init
            .as_ref()
            .is_some_and(|init| self.copies_arrays(init));
        if !is_a_copy {
            self.file_release_acquired(decl.local, ReleasePlan::ByType);
        }
    }

    /// `true` when `init` is a proven array read whole, or a choice between such
    /// arrays: they release the slots, asked as the proof that grouped them asks.
    fn copies_arrays(&self, init: &HirExpr) -> bool {
        arrays_named_by(init, &|array| self.sole_object_owners.contains(&array)).is_some()
    }
}
