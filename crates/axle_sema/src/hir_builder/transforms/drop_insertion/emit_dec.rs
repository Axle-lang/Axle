//! Emit the actual cleanup statement for one owning binding.
//!
//! `mk_dec_stmt` picks the right shape — `StackDtor` for stack-promoted
//! classes with `~Class()`, `FreeArray` for dynamic `T[]` buffers
//! (with a per-element cleanup discriminator), `RefcountDec` for
//! `Shared<T>` bindings. Split out of `mod.rs` because it carries
//! the dispatch logic between the three shapes and is the second
//! largest method on the walker.

use super::{is_heap_array, Walker};
use crate::error::SemanticError;
use axle_diagnostics::Span;
use axle_hir::{
    ArraySize, HirExpr, HirExprKind, HirStmt, HirStmtKind, HirType, LocalId,
};

impl Walker<'_> {
    pub(super) fn mk_dec_stmt(&mut self, local: LocalId, span: Span) -> HirStmt {
        // The binding's recorded type drives the emitted cleanup
        // shape. Reaching this code with a `LocalId` the function
        // never declared means the scope tracker drifted from the
        // function's local table — surface a typed diagnostic and
        // emit an `Error` statement so the rest of the block still
        // walks.
        let Some(local_ty) = self
            .local_tys
            .iter()
            .find(|(id, _)| *id == local)
            .map(|(_, ty)| ty.clone())
        else {
            self.errors.push(SemanticError::cleanup_local_type_missing(
                local.0,
                self.fn_span,
            ));
            return HirStmt::new(HirStmtKind::Error, span);
        };
        let inner = HirExpr::new(
            self.fresh_id(),
            span,
            local_ty.clone(),
            HirExprKind::Local(local),
        );
        if let Some(&class) = self.stack_dtor_classes.get(&local) {
            // A binding ends up in `stack_dtor_classes` only when
            // its init is `HirExprKind::StackAlloc(...)` of a user
            // class with a registered destructor — never a heap
            // array. The invariant is documented in
            // `stack_alloc_class_with_dtor` ; this assert pins it
            // so a future change to that helper can't silently
            // route a dynamic array through `StackDtor` (which
            // would call the dtor on the array head pointer and
            // skip the per-slot walk).
            debug_assert!(
                !is_heap_array(&local_ty),
                "stack_dtor binding {local:?} is a dynamic array — \
                 stack_alloc_class_with_dtor should never register \
                 array bindings"
            );
            return HirStmt::new(HirStmtKind::StackDtor { class, ptr: inner }, span);
        }
        // Dynamic arrays own a libc buffer ; the element type
        // discriminator picks the per-slot release shape so a
        // `Shared<U>[]` releases each refcount and a `User<U>[]`
        // with `~U()` calls the destructor per slot before the
        // buffer is freed.
        if let HirType::Array {
            size: ArraySize::Dynamic,
            elem,
        } = &local_ty
        {
            let element_cleanup = self.classify_array_element(elem);
            return HirStmt::new(
                HirStmtKind::FreeArray {
                    ptr: inner,
                    element_cleanup,
                },
                span,
            );
        }
        let class_id = inner.ty.peel_class_id();
        let dec = HirExpr::new(
            self.fresh_id(),
            span,
            HirType::Unit,
            HirExprKind::RefcountDec {
                class_id,
                inner: Box::new(inner),
            },
        );
        HirStmt::new(HirStmtKind::Expression(dec), span)
    }
}
