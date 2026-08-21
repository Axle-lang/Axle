//! Which cleanup shape a binding needs — the two classification hooks.
//!
//! # Pipeline role
//!
//! Split from [`super::walker_ops`], which *emits* cleanups: scope-exit decs,
//! loop-scope tracking, the return-temp minter. These two answer the question
//! that comes first — given a declaration, what kind of teardown does it owe?
//! One reads a `StackAlloc` of a destructor-bearing class, the other a local
//! `T[]`'s element type.
//!
//! # Entry / exit invariants
//!
//! Entry: the destructor registry is populated (`synth_dtor` has run and
//! `drop_insertion` rebuilt its table from `program.functions`). Exit: every
//! answer is a shape the emitters can lower, and a `None` means *no* cleanup is
//! owed here — never "one is owed but unclassified".

use super::Walker;
use axle_hir::{HirExprKind, HirType, TypeId};

impl Walker<'_> {
    /// Returns the class `TypeId` if `decl.init` is a `StackAlloc`
    /// of a class that owns a user destructor. The cleanup pass
    /// pairs that binding with a `HirStmtKind::StackDtor` so the
    /// dtor runs before the frame pops — without this hook the
    /// dtor would never fire for stack-promoted objects.
    pub(super) fn stack_alloc_class_with_dtor(
        &self,
        decl: &axle_hir::HirVariableDecl,
    ) -> Option<TypeId> {
        let init = decl.init.as_ref()?;
        let HirExprKind::StackAlloc(alloc) = &init.kind else {
            return None;
        };
        // A rebound local gets none. The registration names the *local*, and
        // codegen runs the destructor over whatever it holds at scope exit —
        // the same object only while nothing reassigns it. Rebound, it runs
        // over storage this declaration never allocated, and becomes a
        // **double** teardown once that storage belongs to a tier that runs its
        // own: an arena object registers its destructor with the allocator, and
        // a `StackDtor` reaching the same pointer runs it again. Withholding
        // leaks the declaration's object, which is the direction to be wrong in.
        if self.rebound_locals.contains(&decl.local.0) {
            return None;
        }
        if self.destructors.contains(&alloc.ty) {
            Some(alloc.ty)
        } else {
            None
        }
    }

    /// Per-slot cleanup for a local `T[]`'s element type, resolved
    /// against this walker's destructor registry via the shared
    /// [`axle_hir::ArrayElementCleanup::classify`].
    ///
    /// A local `string[]` is [`StringElemOwnership::Borrowed`]: its
    /// elements may be literals, borrows, or aliased into a collection, so
    /// a per-slot free would risk a double-free. Only a collection's
    /// stamped backing field owns its string elements (see `synth_dtor`).
    pub(super) fn classify_array_element(&self, elem: &HirType) -> axle_hir::ArrayElementCleanup {
        axle_hir::ArrayElementCleanup::classify(
            elem,
            |class| self.destructors.contains(&class),
            axle_hir::StringElemOwnership::Borrowed,
        )
    }
}
