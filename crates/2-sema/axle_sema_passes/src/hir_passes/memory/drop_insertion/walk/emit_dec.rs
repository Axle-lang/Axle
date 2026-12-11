//! Emit the actual cleanup statement for one owning binding.
//!
//! [`Walker::mk_dec_stmt`] picks the right shape — `StackDtor` for
//! stack-promoted classes with a `drop()`, `FreeArray` for dynamic `T[]`
//! buffers (with a per-element cleanup discriminator), `RefcountDec` for
//! `Shared<T>` bindings, `StringFree` for a `string` accumulator.

use axle_diagnostics::Span;
use axle_hir::build::NodeBuilder;
use axle_hir::expr::{EnvTier, HirExprKind};
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir_core::ids::LocalId;
use axle_hir_core::ty::ElementClassFacts;
use axle_hir_core::ty::{ArraySize, HirType};
use axle_hir_core::verdict::{ArrayElementCleanup, ElementOwnership, LastDrop};

use super::carried_fields::StructPlace;
use super::walker::Walker;
use crate::error::SemanticError;
use crate::hir_passes::memory::drop_insertion::program::owned_object::OwnedObjectKind;

impl Walker<'_> {
    /// Emit the cleanup for one owning binding, shaped by its recorded type.
    /// An unknown `LocalId` means the scope tracker drifted from the local
    /// table: surface a typed diagnostic and emit an `Error` statement so the
    /// rest of the block still walks.
    pub(in super::super) fn mk_dec_stmt(&mut self, local: LocalId, span: Span) -> HirStmt {
        self.mk_dec_stmt_over(local, local, span)
    }

    /// [`Self::mk_dec_stmt`] for a release that runs over a **snapshot**: the
    /// shape comes from `shaped_by`, the binding whose plan and stamps describe
    /// the storage, and the statement names `snapshot`, the temp that copied the
    /// value out before a store displaced it.
    ///
    /// Splitting the two lets the release be built while the ledger still holds
    /// the plan of the storage `shaped_by` is about to leave, without filing the
    /// temp as a second name on that backing (which a later move of
    /// `shaped_by` would hand the release to).
    pub(in super::super) fn mk_dec_stmt_over(
        &mut self,
        shaped_by: LocalId,
        snapshot: LocalId,
        span: Span,
    ) -> HirStmt {
        let local = shaped_by;
        let Some(local_ty) = self.local_tys.get(&local).cloned() else {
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
            if self.tables.owning_enums.contains(enum_id) {
                return HirStmt::new(
                    HirStmtKind::DropEnumPayload {
                        local: snapshot,
                        enum_ty: *enum_id,
                    },
                    span,
                );
            }
        }

        // A `let g = make(...)` closure-env owner: free the heap environment at
        // scope exit. Only heap-env closures register here (a stack env dies
        // with the frame), and the stamped layout names the co-owned
        // `Shared<T>` fields to drop.
        if let Some(layout) = self.closure_env_layout(local) {
            let (field_tys, owned_fields) = (layout.field_tys, layout.owned_fields);
            return HirStmt::new(
                HirStmtKind::DropClosureEnv {
                    env_local: snapshot,
                    tier: EnvTier::Heap,
                    field_tys,
                    owned_fields,
                },
                span,
            );
        }
        let inner = self.build_expr(span, local_ty.clone(), HirExprKind::Local(snapshot));

        // A `Future<T>` handle the frame abandons: release the task nobody
        // joins. `walk::decl` registers this only for a launch-minted handle
        // that no path reads, or whose only reads are stores that clear the
        // local — so the cancel is a no-op on a path that gave the handle away
        // and cannot race an owner that survives the frame.
        if local_ty.is_future_handle() {
            return HirStmt::new(HirStmtKind::CancelFutureHandle { handle: inner }, span);
        }

        // Only a `string` accumulator, or its `string | null` lift, registers
        // here (`string_reclaim`); the string door skips a static literal and a
        // null.
        if local_ty.carries_string() {
            return HirStmt::new(HirStmtKind::StringFree(inner), span);
        }

        // A stdlib handle-class owner: `close(handle)` once at scope exit. The
        // teardown `FunctionId` was resolved at registration off
        // `stdlib_handle_teardowns` and copied here, so codegen emits one FFI
        // call.
        if let HirType::User(handle_id) = &local_ty {
            if let Some(&teardown) = self.tables.handle_teardowns.get(handle_id) {
                return HirStmt::new(
                    HirStmtKind::CloseStdlibHandle {
                        handle: inner,
                        teardown,
                    },
                    span,
                );
            }
        }

        // A heap array buffer local (`T[N](v)` / `new T[n]`) freed
        // tier-correctly — the plan (header + libc/huge size) was
        // resolved at registration from the init's alloc strategy.
        if let Some(plan) = self.buffer_plan(local) {
            // An owning-element array (`Shared<U>[]`, an owned class with a
            // dtor) must dec / dtor each live slot before the buffer is freed.
            // `FreeArray` carries that walk, but only over the header-prefixed
            // libc shape; any other owning buffer keeps the cleanup-less
            // `DropArray` and leaks its elements (memory-safe).
            let elem_cleanup = local_ty
                .peel_pointer()
                .map(|e| self.classify_array_element(e, local))
                .unwrap_or(ArrayElementCleanup::None);
            if plan.has_header
                && plan.huge_size.is_none()
                && !matches!(elem_cleanup, ArrayElementCleanup::None)
            {
                return HirStmt::new(
                    HirStmtKind::FreeArray {
                        ptr: inner,
                        element_cleanup: elem_cleanup,
                    },
                    span,
                );
            }

            // `DropArray` frees `ptr - ARRAY_HEADER_SIZE` with no null guard,
            // sound because a binding reaches here only with a registered
            // buffer plan and sema refuses `null` on a `T[]` slot. Guarded
            // `FreeArray` serves the planless population.
            return HirStmt::new(
                HirStmtKind::DropArray {
                    ptr: inner,
                    has_header: plan.has_header,
                    free_size: plan.huge_size,
                },
                span,
            );
        }
        if let Some(class) = self.stack_dtor_class(local) {
            // A `StackDtor` binding is always a `StackAlloc` of a user class,
            // never a dynamic array: the assert stops `stack_alloc_class_with_dtor`
            // from routing an array through it and skipping the per-slot walk.
            debug_assert!(
                !local_ty.is_dynamic_array(),
                "stack_dtor binding {local:?} is a dynamic array — \
                 stack_alloc_class_with_dtor should never register \
                 array bindings"
            );

            // Every destructor's `self` is a pointer. A class local already
            // holds one; a struct local *is* the storage, so it passes its
            // address — reading it would hand the teardown a copy.
            let ptr = if matches!(&local_ty, HirType::User(id) if self.tables.struct_values.contains(id))
            {
                let addr = HirType::HeapOwned(Box::new(local_ty.clone()));
                self.build_expr(span, addr, HirExprKind::AddrOf(Box::new(inner)))
            } else {
                inner
            };
            let dtor = HirStmt::new(HirStmtKind::StackDtor { class, ptr }, span);

            // A struct whose literal carried fields for their own owners
            // empties them first, so the destructor releases only what it took.
            let carried = self.stack_dtor_carried(local);
            return match carried.is_empty() {
                true => dtor,
                false => {
                    let place = StructPlace {
                        local: snapshot,
                        ty: local_ty,
                        class,
                    };
                    self.carried_cleared_before(&place, &carried, dtor, span)
                }
            };
        }

        // Filed only for a binding the element proof cleared (`walk::decl`).
        if let Some(elements) = self.inline_value_elements(&local_ty) {
            return self.inline_elements_teardown(snapshot, &local_ty, elements, span);
        }

        // A payload binder took a `T[]` out of the scrutinee's union, where the
        // variant owned it outright: the arm's release walks the slots with the
        // same evidence `drop_enum` reads on the union field, not the weaker
        // one a local's own buffer carries.
        if self.binder_owns_payload.contains(&local) {
            if let HirType::Array {
                size: ArraySize::Dynamic,
                elem,
            } = &local_ty
            {
                let element_cleanup = ArrayElementCleanup::classify_with_facts(
                    elem,
                    ElementClassFacts {
                        has_dtor: |class| self.tables.destructors.contains(&class),
                        is_trait: |id| self.tables.trait_ids.contains(&id),
                        is_heap_class: |id| self.is_heap_class(id),
                        is_struct_value: |id| self.tables.struct_values.contains(&id),
                    },
                    ElementOwnership::owns_objects(),
                );
                let stmt = HirStmtKind::FreeArray {
                    ptr: inner,
                    element_cleanup,
                };
                return HirStmt::new(stmt, span);
            }
        }

        // Dynamic arrays own a libc buffer; the element-type discriminator
        // picks the per-slot release shape — `Shared<U>[]` releases each
        // refcount, `User<U>[]` calls the destructor per slot before the buffer
        // is freed.
        //
        // A `T[] | null` local reaches here too: the release is this one, which
        // skips a null buffer, never the plan-driven `DropArray` that frees
        // `ptr - header` unconditionally.
        if let HirType::Array {
            size: ArraySize::Dynamic,
            elem,
        } = local_ty.peel_nullable()
        {
            let element_cleanup = self.classify_array_element(elem, local);
            let buffer = self.build_expr(
                span,
                local_ty.peel_nullable().clone(),
                HirExprKind::Local(snapshot),
            );
            return HirStmt::new(
                HirStmtKind::FreeArray {
                    ptr: buffer,
                    element_cleanup,
                },
                span,
            );
        }

        // A single heap object this scope owns — a `HeapOwned<T>` object, the
        // `Nullable<HeapOwned<T>>` a `Shared` recovery yields, or a
        // `Trait` value. The class-erased shape has no single destructor to
        // name, so its release is a run-time dispatch over the trait's
        // implementers; the concrete shape names its class here and codegen
        // asks the destructor registry separately.
        if let Some(drop) = self.owned_object_drop(&local_ty) {
            let kind = match drop.kind {
                OwnedObjectKind::Class => HirStmtKind::DropOwnedObject {
                    // The class of the object, whether or not it has a
                    // destructor: codegen needs it to pick the release matching
                    // the allocation, and asks the destructor question
                    // separately.
                    class_id: local_ty.peel_class_id(),
                    ptr: inner,
                    nullable: drop.nullable,
                },
                OwnedObjectKind::Trait(trait_id) => HirStmtKind::DropTraitObject {
                    trait_id,
                    ptr: inner,
                    nullable: drop.nullable,
                },
            };
            return HirStmt::new(kind, span);
        }

        // A `Weak<T>` local releases its weak ref (`axle_weak_decrement`)
        // — NOT a strong refcount dec. Distinct from the `HeapShared` /
        // `Nullable<HeapShared>` fallthrough below.
        if matches!(&local_ty, HirType::HeapWeak(_)) {
            let dec = self.build_expr(span, HirType::Unit, HirExprKind::WeakDec(Box::new(inner)));
            return HirStmt::new(HirStmtKind::Expression(dec), span);
        }
        let class_id = inner.ty.peel_class_id();

        // A co-owner released later in this same batch keeps the count above
        // one here, so the last-drop arm is unreachable — see
        // [`Walker::mark_release_order`]. Read from the batch, never re-derived.
        let last_drop = if self.ruled_out.contains(&local) {
            LastDrop::RuledOut
        } else {
            LastDrop::Possible
        };
        let dec = self.build_expr(
            span,
            HirType::Unit,
            HirExprKind::RefcountDec {
                nullability: inner
                    .operand_nullability_with(|id| self.local_nullability.get(&id).copied()),
                class_id,
                inner: Box::new(inner),
                atomicity: Default::default(),
                last_drop,
            },
        );
        HirStmt::new(HirStmtKind::Expression(dec), span)
    }
}

#[cfg(test)]
mod tests {
    use axle_common::Mutability;
    use axle_hir::expr::{HirAllocation, HirExpr};
    use axle_hir::program::{HirFunction, HirLocal, HirProgram};
    use axle_hir::stmt::{HirBlock, HirVariableDecl};
    use axle_hir_core::ids::{HirNodeId, TypeId};
    use axle_hir_core::verdict::HirAllocStrategy;

    use super::*;
    use crate::hir_passes::memory::drop_insertion;
    use crate::hir_passes::memory::drop_insertion::ledger::scope::{CleanupEntry, ExitEdge};
    use crate::hir_passes::memory::drop_insertion::test_support::Fixture;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn shared_ty() -> HirType {
        HirType::HeapShared(Box::new(HirType::I32))
    }

    /// A walker over `fx` whose local table holds exactly `local_tys`.
    fn walker_with_locals(fx: &mut Fixture, local_tys: Vec<(LocalId, HirType)>) -> Walker<'_> {
        let mut w = Fixture::walker(fx);
        w.local_tys = local_tys.into_iter().collect();
        w
    }

    /// A `Shared<T>` binding at scope exit releases one strong reference:
    /// the emitted statement is an `Expression(RefcountDec)` whose operand
    /// reads the binding itself — the shape codegen's decrement-and-drop
    /// block consumes.
    #[test]
    fn test_mk_dec_stmt_shared_binding_emits_refcount_dec_on_local() {
        let mut fx = Fixture::new();
        let mut w = walker_with_locals(&mut fx, vec![(LocalId::new(0), shared_ty())]);
        let stmt = w.mk_dec_stmt(LocalId::new(0), sp());
        match &stmt.kind {
            HirStmtKind::Expression(e) => match &e.kind {
                HirExprKind::RefcountDec { inner, .. } => {
                    assert!(
                        matches!(inner.kind, HirExprKind::Local(id) if id == LocalId::new(0)),
                        "the dec must read the Shared binding itself"
                    );
                }
                _ => panic!("a Shared binding must dec via RefcountDec"),
            },
            _ => panic!("a Shared binding's cleanup must be an Expression statement"),
        }
        assert!(
            fx.errors.is_empty(),
            "a declared binding must emit its dec without a diagnostic"
        );
    }

    /// A `string` binding is released through `StringFree` — never through
    /// the `RefcountDec` fallthrough, which would read a refcount header a
    /// string buffer does not have.
    #[test]
    fn test_mk_dec_stmt_string_binding_emits_string_free() {
        let mut fx = Fixture::new();
        let mut w = walker_with_locals(&mut fx, vec![(LocalId::new(0), HirType::String)]);
        let stmt = w.mk_dec_stmt(LocalId::new(0), sp());
        assert!(
            matches!(&stmt.kind, HirStmtKind::StringFree(e)
                if matches!(e.kind, HirExprKind::Local(id) if id == LocalId::new(0))),
            "a string binding must be released by StringFree over itself"
        );
    }

    /// A `string | null` accumulator is released through `StringFree` as well:
    /// the nullable shares the buffer's pointer and the string door skips a
    /// null, whereas the refcount fallthrough would read a header it lacks.
    #[test]
    fn test_mk_dec_stmt_nullable_string_binding_emits_string_free() {
        let mut fx = Fixture::new();
        let nullable = HirType::Nullable(Box::new(HirType::String));
        let mut w = walker_with_locals(&mut fx, vec![(LocalId::new(0), nullable)]);
        let stmt = w.mk_dec_stmt(LocalId::new(0), sp());
        assert!(
            matches!(&stmt.kind, HirStmtKind::StringFree(e)
                if matches!(e.kind, HirExprKind::Local(id) if id == LocalId::new(0))),
            "a nullable string binding must be released by StringFree over itself"
        );
    }

    /// A `HeapOwned<T>` binding (a `try_unwrap` recovery / fresh-call
    /// owner) is torn down with `DropOwnedObject`: dtor-then-free at the
    /// raw pointer, non-nullable for the strict `HeapOwned` form, with no
    /// destructor class when the payload has none registered.
    #[test]
    fn test_mk_dec_stmt_owned_object_emits_drop_owned_object() {
        let mut fx = Fixture::new();
        let owned = HirType::HeapOwned(Box::new(HirType::I32));
        let mut w = walker_with_locals(&mut fx, vec![(LocalId::new(0), owned)]);
        let stmt = w.mk_dec_stmt(LocalId::new(0), sp());
        match &stmt.kind {
            HirStmtKind::DropOwnedObject {
                class_id,
                ptr,
                nullable,
            } => {
                assert!(class_id.is_none(), "no destructor registered for i32");
                assert!(!*nullable, "a strict HeapOwned binding is non-nullable");
                assert!(
                    matches!(ptr.kind, HirExprKind::Local(id) if id == LocalId::new(0)),
                    "the drop must free the binding's own pointer"
                );
            }
            _ => panic!("a HeapOwned binding must be released via DropOwnedObject"),
        }
    }

    /// A dynamic `T[]` binding with no registered buffer plan rides the
    /// `FreeArray` path; a POD element type carries no per-slot cleanup.
    #[test]
    fn test_mk_dec_stmt_dynamic_array_emits_free_array_pod_cleanup() {
        let mut fx = Fixture::new();
        let arr = HirType::Array {
            size: ArraySize::Dynamic,
            elem: Box::new(HirType::I32),
        };
        let mut w = walker_with_locals(&mut fx, vec![(LocalId::new(0), arr)]);
        let stmt = w.mk_dec_stmt(LocalId::new(0), sp());
        match &stmt.kind {
            HirStmtKind::FreeArray {
                ptr,
                element_cleanup,
            } => {
                assert!(
                    matches!(element_cleanup, ArrayElementCleanup::None),
                    "a POD element type needs no per-slot cleanup"
                );
                assert!(matches!(ptr.kind, HirExprKind::Local(_)));
            }
            _ => panic!("a dynamic T[] binding must be released via FreeArray"),
        }
    }

    /// A `LocalId` the function never declared means the scope tracker
    /// drifted from the local table: `mk_dec_stmt` must surface a typed
    /// diagnostic and emit an `Error` statement — never a dec over an
    /// unknown type (CONV-023: an impossible case is data, not a crash).
    #[test]
    fn test_mk_dec_stmt_unknown_local_emits_error_stmt_not_dec() {
        let mut fx = Fixture::new();
        let mut w = walker_with_locals(&mut fx, Vec::new());
        let stmt = w.mk_dec_stmt(LocalId::new(7), sp());
        assert!(
            matches!(stmt.kind, HirStmtKind::Error),
            "an undeclared binding must produce an Error statement, not a cleanup"
        );
        assert_eq!(
            fx.errors.len(),
            1,
            "the missing-type drift must record exactly one diagnostic"
        );
    }

    /// A `Shared` binding consumed by a `unshare` transition has
    /// its storage reclaimed by the transition lowering itself — the full
    /// pass must emit NO scope-exit `RefcountDec` for it, or the count is
    /// dropped twice (double-free).
    #[test]
    fn test_run_transition_consumed_binding_emits_no_dec() {
        let s = LocalId::new(0);
        let alloc = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            shared_ty(),
            HirExprKind::SharedAlloc(HirAllocation {
                escape: Default::default(),
                ctor: Default::default(),
                ctor_fid: None,
                ty: TypeId::new(1),
                args: vec![],
                strategy: HirAllocStrategy::default(),
                unwind: Default::default(),
            }),
        );
        let decl = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: s,
                name: "s".into(),
                ty: shared_ty(),
                init: Some(alloc),
                mutability: Mutability::Mutable,
            }),
            sp(),
        );
        let unwrap = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Nullable(Box::new(HirType::HeapOwned(Box::new(HirType::I32)))),
            HirExprKind::TryUnwrapShared(Box::new(axle_hir::expr::HirTryUnwrap {
                inner: Box::new(HirExpr::new(
                    HirNodeId::new(0),
                    sp(),
                    shared_ty(),
                    HirExprKind::Local(s),
                )),
                nullability: Default::default(),
            })),
        );
        let consume = HirStmt::new(HirStmtKind::Expression(unwrap), sp());
        let mut prog = HirProgram::new();
        prog.push_function(HirFunction {
            name: "f".into(),
            return_type: HirType::Unit,
            body: HirBlock::new(vec![decl, consume], sp()),
            locals: vec![HirLocal {
                id: s,
                name: "s".into(),
                ty: shared_ty(),
                span: sp(),
                ..Default::default()
            }],
            span: sp(),
            ..Default::default()
        });
        let mut errors = Vec::new();
        // `escape_promote` is mandatory, so a real program carries the bit; a
        // hand-built one must say so or the pass refuses it.
        prog.analyses_run.escape_analysis = true;
        drop_insertion::run(&mut prog, &mut errors);
        assert!(errors.is_empty(), "unexpected errors: {errors:?}");
        let dec_count = prog.functions[0]
            .body
            .stmts
            .iter()
            .filter(|st| match &st.kind {
                HirStmtKind::Expression(e) => {
                    matches!(e.kind, HirExprKind::RefcountDec { .. })
                }
                _ => false,
            })
            .count();
        assert_eq!(
            dec_count, 0,
            "a transition-consumed Shared binding must not also get a scope-exit dec"
        );
    }

    /// The `RefcountDec` a shared release emitted, read as its verdict.
    fn refcount_last_drop(stmt: &HirStmt) -> Option<&LastDrop> {
        match &stmt.kind {
            HirStmtKind::Expression(e) => match &e.kind {
                HirExprKind::RefcountDec { last_drop, .. } => Some(last_drop),
                _ => None,
            },
            _ => None,
        }
    }

    /// A `Weak<T>` binding releases its weak reference, never a strong count: a
    /// `RefcountDec` over it would decrement a count `downgrade` never raised.
    #[test]
    fn test_mk_dec_stmt_weak_binding_emits_weak_dec() {
        let mut fx = Fixture::new();
        let weak = HirType::HeapWeak(Box::new(HirType::I32));
        let mut w = walker_with_locals(&mut fx, vec![(LocalId::new(0), weak)]);
        let stmt = w.mk_dec_stmt(LocalId::new(0), sp());
        assert!(
            matches!(&stmt.kind, HirStmtKind::Expression(e)
                if matches!(&e.kind, HirExprKind::WeakDec(inner)
                    if matches!(inner.kind, HirExprKind::Local(id) if id == LocalId::new(0)))),
            "a weak binding must be released by WeakDec over itself"
        );
    }

    /// A shared release a co-owner follows in its batch is ruled out, so it is
    /// never the release that reaches zero.
    #[test]
    fn test_mk_dec_stmt_shared_release_with_a_co_owner_after_it_is_ruled_out() {
        let mut fx = Fixture::new();
        let mut w = walker_with_locals(&mut fx, vec![(LocalId::new(0), shared_ty())]);
        w.ruled_out.insert(LocalId::new(0));
        let stmt = w.mk_dec_stmt(LocalId::new(0), sp());
        assert!(
            matches!(refcount_last_drop(&stmt), Some(LastDrop::RuledOut)),
            "a release a co-owner outlives must not be marked as a possible last drop"
        );
    }

    /// With no co-owner later in the batch a shared release may be the last
    /// share, so it stays a possible last drop.
    #[test]
    fn test_mk_dec_stmt_shared_release_without_a_co_owner_is_possible() {
        let mut fx = Fixture::new();
        let mut w = walker_with_locals(&mut fx, vec![(LocalId::new(0), shared_ty())]);
        let stmt = w.mk_dec_stmt(LocalId::new(0), sp());
        assert!(
            matches!(refcount_last_drop(&stmt), Some(LastDrop::Possible)),
            "a lone share can be the one that frees the object"
        );
    }

    /// `T[] | null` is released by the same `FreeArray` as a non-null `T[]`, over
    /// the buffer itself: the null case is the statement's, not a second plan.
    #[test]
    fn test_mk_dec_stmt_nullable_dynamic_array_emits_free_array_on_the_buffer() {
        let mut fx = Fixture::new();
        let nullable_array = HirType::Nullable(Box::new(HirType::Array {
            size: ArraySize::Dynamic,
            elem: Box::new(HirType::I32),
        }));
        let mut w = walker_with_locals(&mut fx, vec![(LocalId::new(0), nullable_array)]);
        let stmt = w.mk_dec_stmt(LocalId::new(0), sp());
        assert!(
            matches!(&stmt.kind, HirStmtKind::FreeArray { ptr, .. }
                if matches!(ptr.kind, HirExprKind::Local(id) if id == LocalId::new(0))),
            "a nullable array must be freed through FreeArray over its own buffer"
        );
    }

    /// A `Future<T>` the frame abandons is cancelled, not freed: the runtime owns
    /// the task it names, and a free would race it.
    #[test]
    fn test_mk_dec_stmt_future_handle_emits_cancel_handle() {
        let mut fx = Fixture::new();
        let future = HirType::Future(Box::new(HirType::I32));
        let mut w = walker_with_locals(&mut fx, vec![(LocalId::new(0), future)]);
        let stmt = w.mk_dec_stmt(LocalId::new(0), sp());
        assert!(
            matches!(&stmt.kind, HirStmtKind::CancelFutureHandle { handle }
                if matches!(handle.kind, HirExprKind::Local(id) if id == LocalId::new(0))),
            "an abandoned future must be cancelled, not freed"
        );
    }

    /// The verdict a batch leaves is the one the emitted release reads: of two
    /// aliased shares, the one released first is ruled out and the last is not.
    #[test]
    fn test_batch_then_emit_marks_the_earlier_alias_release_ruled_out() {
        let mut fx = Fixture::new();
        let mut w = walker_with_locals(
            &mut fx,
            vec![
                (LocalId::new(0), shared_ty()),
                (LocalId::new(1), shared_ty()),
            ],
        );
        w.shared_roots.insert(LocalId::new(0), LocalId::new(1));
        w.batch(
            vec![
                CleanupEntry::Release(LocalId::new(0)),
                CleanupEntry::Release(LocalId::new(1)),
            ],
            ExitEdge::Normal,
        );
        let earlier = w.mk_dec_stmt(LocalId::new(0), sp());
        let last = w.mk_dec_stmt(LocalId::new(1), sp());
        assert!(
            matches!(refcount_last_drop(&earlier), Some(LastDrop::RuledOut)),
            "the earlier share has a co-owner still counted after it"
        );
        assert!(
            matches!(refcount_last_drop(&last), Some(LastDrop::Possible)),
            "the last share has no co-owner after it"
        );
    }

    /// A later batch does not inherit the verdict of an earlier one: a release
    /// alone in its batch is a possible last drop again.
    #[test]
    fn test_mk_dec_stmt_after_a_later_batch_is_possible_again() {
        let mut fx = Fixture::new();
        let mut w = walker_with_locals(
            &mut fx,
            vec![
                (LocalId::new(0), shared_ty()),
                (LocalId::new(1), shared_ty()),
            ],
        );
        w.shared_roots.insert(LocalId::new(0), LocalId::new(1));
        w.batch(
            vec![
                CleanupEntry::Release(LocalId::new(0)),
                CleanupEntry::Release(LocalId::new(1)),
            ],
            ExitEdge::Normal,
        );
        w.batch(
            vec![CleanupEntry::Release(LocalId::new(0))],
            ExitEdge::Normal,
        );
        let stmt = w.mk_dec_stmt(LocalId::new(0), sp());
        assert!(
            matches!(refcount_last_drop(&stmt), Some(LastDrop::Possible)),
            "a stale verdict would withhold the free of an object this share frees"
        );
    }
}
