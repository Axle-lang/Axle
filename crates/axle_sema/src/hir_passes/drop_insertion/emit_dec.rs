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
use axle_hir::{ArraySize, HirExpr, HirExprKind, HirStmt, HirStmtKind, HirType, LocalId};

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
        // An owning-payload enum local: free the active variant's owned
        // fields by tag at scope exit. The enum is an inline value — no
        // allocation to free, just the embedded resources.
        if let HirType::User(enum_id) = &local_ty {
            if self.owning_enums.contains(enum_id) {
                return HirStmt::new(
                    HirStmtKind::DropEnumPayload {
                        local,
                        enum_ty: *enum_id,
                    },
                    span,
                );
            }
        }
        let inner = HirExpr::new(
            self.fresh_id(),
            span,
            local_ty.clone(),
            HirExprKind::Local(local),
        );
        // A heap array buffer local (`T[N](v)` / `malloc<T>(n)`) freed
        // tier-correctly — the plan (header + libc/huge size) was
        // resolved at registration from the init's alloc strategy.
        if let Some(plan) = self.array_drops.get(&local).copied() {
            return HirStmt::new(
                HirStmtKind::DropArray {
                    ptr: inner,
                    has_header: plan.has_header,
                    free_size: plan.huge_size,
                },
                span,
            );
        }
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
        // A plain `HeapOwned<T>` object (or `Nullable<HeapOwned<T>>`):
        // dtor-then-`libc::free` at the raw pointer (no header offset).
        // Reached only for bindings `handle_stmt` registered with a real
        // heap init, so the `free` is the sole release.
        let nullable = matches!(
            &local_ty,
            HirType::Nullable(inner) if matches!(inner.as_ref(), HirType::HeapOwned(_))
        );
        if nullable || matches!(&local_ty, HirType::HeapOwned(_)) {
            let class_id = local_ty
                .peel_class_id()
                .filter(|c| self.destructors.contains_key(c));
            return HirStmt::new(
                HirStmtKind::DropOwnedObject {
                    class_id,
                    ptr: inner,
                    nullable,
                },
                span,
            );
        }
        // A `Weak<T>` local releases its weak ref (`axle_weak_decrement`)
        // — NOT a strong refcount dec. Distinct from the `HeapShared` /
        // `Nullable<HeapShared>` fallthrough below.
        if matches!(&local_ty, HirType::HeapWeak(_)) {
            let dec = HirExpr::new(
                self.fresh_id(),
                span,
                HirType::Unit,
                HirExprKind::WeakDec(Box::new(inner)),
            );
            return HirStmt::new(HirStmtKind::Expression(dec), span);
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
