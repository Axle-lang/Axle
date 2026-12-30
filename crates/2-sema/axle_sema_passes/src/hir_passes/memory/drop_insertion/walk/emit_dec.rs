//! The statement that releases one name.
//!
//! ```text
//!  a name to release
//!    │
//!    ├─ the ledger kept a plan?   the allocation said how it is freed
//!    │     environment            DropClosureEnv
//!    │     buffer                 FreeArray when its slots owe a release, DropArray
//!    │     storage in the frame   StackDtor
//!    │
//!    └─ otherwise its type says it all
//!          struct                 StackDtor
//!          enum, stdlib handle    DropEnumPayload, CloseStdlibHandle
//!          task, string           CancelFutureHandle, StringFree
//!          T[N], T[]              one release per slot, FreeArray
//!          object, trait value    DropOwnedObject, DropTraitObject
//!          count                  WeakDec, RefcountDec
//! ```
//!
//! Entry: a name whose release was filed. Exit: one statement; a name the local table
//! does not know is a diagnostic and an `Error` statement, and the walk goes on.

use axle_diagnostics::Span;
use axle_hir_core::ids::{LocalId, TypeId};
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{ArrayElementCleanup, ElementOwnership, LastDrop};

use axle_hir::build::NodeBuilder;
use axle_hir::expr::{EnvTier, HirExpr, HirExprKind};
use axle_hir::stmt::{HirStmt, HirStmtKind, ReleasedStorage};

use super::carried_fields::StructPlace;
use super::walker::Walker;
use crate::error::SemanticError;
use crate::hir_analyses::alloc_routing::ArrayBufferDrop;
use crate::hir_passes::memory::drop_insertion::program::owned_object::{
    OwnedObjectDrop, OwnedObjectKind,
};

/// A name about to be released.
struct ReleasedName {
    /// The binding whose plan and stamps describe the storage.
    shaped_by: LocalId,
    /// The name the statement reads the storage from.
    read_from: LocalId,
    ty: HirType,
    span: Span,
}

impl ReleasedName {
    /// The element of the `T[]`, or `T[] | null`, this name holds.
    fn dynamic_array_element(&self) -> Option<&HirType> {
        let array = self.ty.peel_nullable();
        array.array_element().filter(|_| array.is_dynamic_array())
    }
}

impl Walker<'_> {
    /// The statement that releases `local`.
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
        let Some(ty) = self.local_tys.get(&shaped_by).cloned() else {
            self.errors.push(SemanticError::cleanup_local_type_missing(
                shaped_by,
                self.fn_span,
            ));
            return HirStmt::new(HirStmtKind::Error, span);
        };
        let name = ReleasedName {
            shaped_by,
            read_from: snapshot,
            ty,
            span,
        };
        match self.release_by_plan(&name) {
            Some(release) => release,
            None => self.release_by_type(&name),
        }
    }

    /// The release the allocation settled, when the ledger kept a plan for it.
    fn release_by_plan(&mut self, name: &ReleasedName) -> Option<HirStmt> {
        if let Some(layout) = self.closure_env_layout(name.shaped_by) {
            let teardown = HirStmtKind::DropClosureEnv {
                storage: ReleasedStorage::Local(name.read_from),
                tier: EnvTier::Heap,
                field_tys: layout.field_tys,
                owned_fields: layout.owned_fields,
            };
            return Some(HirStmt::new(teardown, name.span));
        }
        if let Some(plan) = self.buffer_plan(name.shaped_by) {
            return Some(self.release_buffer(name, plan));
        }
        self.stack_dtor_class(name.shaped_by)
            .map(|class| self.release_frame_storage(name, class))
    }

    /// Free a buffer at the tier and offset its allocation chose.
    ///
    /// Only `FreeArray` walks the slots first, and only over a libc buffer with its
    /// header. Elements that owe a release in any other buffer are left.
    ///
    /// `DropArray` has no null guard: a name with a plan holds a `T[]`, and sema refuses
    /// `null` there.
    fn release_buffer(&mut self, name: &ReleasedName, plan: ArrayBufferDrop) -> HirStmt {
        let ptr = self.read_released(name);
        let element = name.ty.array_element().or_else(|| name.ty.peel_pointer());
        let element_cleanup = element.map_or(ArrayElementCleanup::None, |element| {
            self.emit_elements_release(element, name.shaped_by)
        });

        let walks_its_slots = plan.has_header
            && plan.huge_size.is_none()
            && !matches!(element_cleanup, ArrayElementCleanup::None);
        let release = match walks_its_slots {
            true => HirStmtKind::FreeArray {
                ptr,
                element_cleanup,
            },
            false => HirStmtKind::DropArray {
                ptr,
                has_header: plan.has_header,
                free_size: plan.huge_size,
            },
        };
        HirStmt::new(release, name.span)
    }

    /// Run the destructor of `class` over storage the frame reclaims.
    ///
    /// A struct whose literal only carried some fields empties those first, and its
    /// destructor skips a null.
    fn release_frame_storage(&mut self, name: &ReleasedName, class: TypeId) -> HirStmt {
        debug_assert!(
            !name.ty.is_dynamic_array(),
            "a dynamic array is released by its slot walk, never by a class destructor"
        );
        let ptr = self.address_for_destructor(name);
        let destructor = HirStmt::new(HirStmtKind::StackDtor { class, ptr }, name.span);

        let carried = self.stack_dtor_carried(name.shaped_by);
        if carried.is_empty() {
            return destructor;
        }
        let place = StructPlace {
            local: name.read_from,
            ty: name.ty.clone(),
            class,
        };
        self.carried_cleared_before(&place, &carried, destructor, name.span)
    }

    /// The `self` a destructor is called with. A class name holds a pointer already. A
    /// struct name *is* the storage: read, it would hand the destructor a copy.
    fn address_for_destructor(&mut self, name: &ReleasedName) -> HirExpr {
        let value = self.read_released(name);
        match &name.ty {
            HirType::User(id) if self.tables.struct_values.contains(id) => {
                let address = HirType::HeapOwned(Box::new(name.ty.clone()));
                self.build_expr(name.span, address, HirExprKind::AddrOf(Box::new(value)))
            }
            _ => value,
        }
    }

    /// The release the type of the name settles by itself.
    fn release_by_type(&mut self, name: &ReleasedName) -> HirStmt {
        if let HirType::User(id) = name.ty {
            if self.tables.value_destructors.contains(&id) {
                return self.release_frame_storage(name, id);
            }
        }
        if let Some(release) = self.release_of_registered_type(name) {
            return HirStmt::new(release, name.span);
        }
        if let Some(slots) = self.inline_elements(&name.ty) {
            let array = self.read_released(name);
            return self.build_slot_releases(&array, &slots, name.span);
        }

        let release = if name.ty.is_future_handle() {
            HirStmtKind::CancelFutureHandle {
                handle: self.read_released(name),
            }
        } else if name.ty.carries_string() {
            HirStmtKind::StringFree(self.read_released(name))
        } else if let Some(element) = name.dynamic_array_element() {
            self.release_of_unplanned_array(name, element)
        } else if let Some(object) = self.owned_object_drop(&name.ty) {
            self.release_of_object(name, &object)
        } else {
            HirStmtKind::Expression(self.give_count_back(name))
        };
        HirStmt::new(release, name.span)
    }

    /// The release of a type the program tables name: an enum whose payloads own
    /// storage, or a stdlib handle, whose registry slot is closed.
    fn release_of_registered_type(&mut self, name: &ReleasedName) -> Option<HirStmtKind> {
        let HirType::User(id) = &name.ty else {
            return None;
        };
        if self.tables.owning_enums.contains(id) {
            return Some(HirStmtKind::DropEnumPayload {
                storage: ReleasedStorage::Local(name.read_from),
                enum_ty: *id,
            });
        }
        let teardown = *self.tables.handle_teardowns.get(id)?;
        Some(HirStmtKind::CloseStdlibHandle {
            handle: self.read_released(name),
            teardown,
        })
    }

    /// Free a `T[]` nobody kept a plan for. The runtime reads the tier off the header,
    /// and skips the null of a `T[] | null`.
    fn release_of_unplanned_array(
        &mut self,
        name: &ReleasedName,
        element: &HirType,
    ) -> HirStmtKind {
        // The variant owned the array outright, which is more than a local's own buffer
        // can prove of its elements.
        let taken_from_an_enum =
            self.binder_owns_payload.contains(&name.shaped_by) && name.ty.is_dynamic_array();
        let element_cleanup = match taken_from_an_enum {
            true => self
                .tables
                .slots()
                .cleanup_of(element, ElementOwnership::owns_objects()),
            false => self.emit_elements_release(element, name.shaped_by),
        };

        let buffer = name.ty.peel_nullable().clone();
        HirStmtKind::FreeArray {
            ptr: self.build_expr(name.span, buffer, HirExprKind::Local(name.read_from)),
            element_cleanup,
        }
    }

    /// Release one object. A trait value has no single destructor to name: its release is
    /// a dispatch at run time.
    ///
    /// A name declared without a value holds a null until its first store, whatever its
    /// type says, and a destructor may not run over that null.
    fn release_of_object(&mut self, name: &ReleasedName, object: &OwnedObjectDrop) -> HirStmtKind {
        let ptr = self.read_released(name);
        let nullable = object.nullable || self.null_starts.contains(name.shaped_by);
        match object.kind {
            // The class of the object, whether or not it has a destructor: codegen picks
            // the free that matches the allocation by it.
            OwnedObjectKind::Class => HirStmtKind::DropOwnedObject {
                class_id: name.ty.peel_class_id(),
                ptr,
                nullable,
            },
            OwnedObjectKind::Trait(trait_id) => HirStmtKind::DropTraitObject {
                trait_id,
                ptr,
                nullable,
            },
        }
    }

    /// Give back the count `name` holds, weak or strong.
    fn give_count_back(&mut self, name: &ReleasedName) -> HirExpr {
        let handle = self.read_released(name);
        let release = match &name.ty {
            HirType::HeapWeak(_) => HirExprKind::WeakDec(Box::new(handle)),
            _ => HirExprKind::RefcountDec {
                nullability: handle
                    .operand_nullability_with(|id| self.local_nullability.get(&id).copied()),
                class_id: name.ty.peel_class_id(),
                inner: Box::new(handle),
                atomicity: Default::default(),
                last_drop: self.last_drop_of(name.shaped_by),
            },
        };
        self.build_expr(name.span, HirType::Unit, release)
    }

    /// Whether giving `local`'s count back can be the last of its object: it cannot when
    /// a co-owner is released later in the same batch ([`Walker::mark_release_order`]).
    fn last_drop_of(&self, local: LocalId) -> LastDrop {
        match self.ruled_out.contains(&local) {
            true => LastDrop::RuledOut,
            false => LastDrop::Possible,
        }
    }

    fn read_released(&mut self, name: &ReleasedName) -> HirExpr {
        self.build_expr(
            name.span,
            name.ty.clone(),
            HirExprKind::Local(name.read_from),
        )
    }
}

#[cfg(test)]
mod tests {
    use axle_common::Mutability;
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::ty::ArraySize;
    use axle_hir_core::verdict::HirAllocStrategy;

    use axle_hir::expr::HirAllocation;
    use axle_hir::program::{HirFunction, HirLocal, HirProgram};
    use axle_hir::stmt::{HirBlock, HirVariableDecl};

    use super::*;
    use crate::hir_passes::memory::drop_insertion;
    use crate::hir_passes::memory::drop_insertion::ledger::scope::CleanupEntry;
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
        w.mark_release_order(
            [
                CleanupEntry::Release(LocalId::new(0)),
                CleanupEntry::Release(LocalId::new(1)),
            ]
            .iter(),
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
        w.mark_release_order(
            [
                CleanupEntry::Release(LocalId::new(0)),
                CleanupEntry::Release(LocalId::new(1)),
            ]
            .iter(),
        );
        w.mark_release_order([CleanupEntry::Release(LocalId::new(0))].iter());
        let stmt = w.mk_dec_stmt(LocalId::new(0), sp());
        assert!(
            matches!(refcount_last_drop(&stmt), Some(LastDrop::Possible)),
            "a stale verdict would withhold the free of an object this share frees"
        );
    }
}
