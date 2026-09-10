//! Per-field cleanup classification and statement synthesis for the
//! destructor synthesiser: maps an owned field type to its release
//! shape (`FreeArray` / `RefcountDec` / `DropObject` / `WeakDec`) and
//! builds the matching `self.field` cleanup statement. Entry
//! invariant: the field index is the flattened layout index; exit
//! invariant: the emitted statement releases exactly that field, and
//! `is_owned_heap_field` stays in lockstep with `owned_field_cleanup`.

use std::collections::HashSet;

use axle_hir::PointerNullability;
use axle_hir::{
    ArrayElementCleanup, ArraySize, ElementOwnership, HirExpr, HirExprKind, HirFieldExpr, HirStmt,
    HirStmtKind, HirType, NodeIdAllocator, ParamId, SlotOwnership, TypeId,
};

/// `true` for a field whose value owns a heap allocation this pass
/// knows how to release. The element cleanup of an owned `T[]` reuses
/// the shared [`ArrayElementCleanup::classify`] so a synthesised dtor
/// and a local's scope-exit cleanup release the same element shape.
///
/// `string_elems` gates the `string[]` field: a collection backing array
/// stamped element-owning at instantiation passes [`SlotOwnership::Owned`]
/// (each live slot is `FreeString`d); a plain user `string[]` field passes
/// [`SlotOwnership::Borrowed`] and its elements are left alone.
///
/// The **object** face of that evidence is [`SlotOwnership::Owned`] here and
/// takes no parameter: a `T[]` field reached by this walk is a field of the
/// class whose destructor is being synthesised, and a field is filled only by
/// an `own` / `new` value — a borrow is E0513 — so the parent's destructor is
/// the sole releaser of what the field's slots hold. That is the same
/// single-ownership argument the `HeapOwned` arm below rests on, applied one
/// level deeper.
pub(crate) fn owned_field_cleanup(
    ty: &HirType,
    has_dtor: &HashSet<TypeId>,
    string_elems: SlotOwnership,
    owns_string: bool,
) -> Option<FieldCleanup> {
    match ty {
        HirType::Array {
            size: ArraySize::Dynamic,
            elem,
        } => Some(FieldCleanup::FreeArray(ArrayElementCleanup::classify(
            elem,
            |c| has_dtor.contains(&c),
            ElementOwnership {
                strings: string_elems,
                objects: SlotOwnership::Owned,
            },
        ))),
        HirType::HeapShared(_) => Some(FieldCleanup::RefcountDec),
        // A single-object `HeapOwned<T>` field owns one heap allocation:
        // release it at the parent's destruction, running the class
        // destructor first when there is one. Sound by single-ownership: the
        // field is filled only by an `own` / `new` value (a borrow would be
        // E0513), so the parent dtor is the sole releaser.
        //
        // The payload is the pointee's class, and `None` only when the pointee
        // is not a class at all — never a way of saying "no destructor", which
        // is a different question asked of the member registry.
        HirType::HeapOwned(inner) => Some(FieldCleanup::DropObject(inner.peel_class_id())),
        // A `Weak<T>` field releases one weak reference at the parent's
        // destruction (`axle_weak_decrement`) — NOT a strong dec. Without
        // it the weak slot never reaches zero and the refcount block leaks,
        // defeating the cycle-break a `Weak` edge exists to provide.
        HirType::HeapWeak(_) => Some(FieldCleanup::WeakDec),

        // Everything below owns nothing this teardown could release, and each
        // is named rather than swept into a `_`. That arm answers "no
        // release" for every variant nobody considered, and at the one place
        // it is read that is indistinguishable from "this type owns nothing" —
        // which is how a whole shape comes to leak with nothing red. A new
        // `HirType` must break this match and be classified.
        //
        // A **static-size** array is stored inline in the object, so the
        // parent's own storage is its storage and there is nothing separate to
        // free. A `Borrow`, a raw `Ptr`, an `ArenaRef` and a `Vec` lane name
        // storage somebody else releases — the arena frees its own, and a
        // borrow is by definition not this object's to free.
        HirType::Array {
            size: ArraySize::Static(_),
            ..
        }
        | HirType::Borrow(_)
        | HirType::Ptr(_)
        | HirType::ArenaRef(..)
        | HirType::Vec { .. } => None,

        // A `string` field is the one shape the type cannot answer: it holds a
        // literal — static storage, where a release is a crash — or a fresh
        // allocation, where the absence of one is a buffer per object. The
        // answer comes from what the program stores into the field, which is
        // `owned_string_fields`, and it arrives here as `owns_string`.
        HirType::String if owns_string => Some(FieldCleanup::FreeString),
        HirType::String => None,

        // A field holding a **value** of a type that has a teardown — a
        // struct with owning fields of its own. It is laid out inside this
        // object, so there is no allocation to free and no pointer to
        // follow: the teardown runs over the field's address, and what it
        // releases is one level down.
        //
        // Without this arm a nested owner is storage nothing decides about:
        // the inner value has no binding of its own, so no scope exit reaches
        // it, and the outer teardown walked past it.
        HirType::User(tid) if has_dtor.contains(tid) => Some(FieldCleanup::NestedValue(*tid)),

        // Scalars, `Unit`, a tuple of them, a function value, a `Task` /
        // `Future` handle, a `Range`, a `Nullable` payload, a `User` value
        // whose type has no teardown, a `TypeParam` in an uninstantiated
        // template, and the error type: none is a heap allocation this object
        // owns.
        HirType::I8
        | HirType::I16
        | HirType::I32
        | HirType::I64
        | HirType::U8
        | HirType::U16
        | HirType::U32
        | HirType::U64
        | HirType::F32
        | HirType::F64
        | HirType::Bool
        | HirType::Char
        | HirType::Unit
        | HirType::Tuple(_)
        | HirType::Function(_)
        | HirType::Task(_)
        | HirType::Future(_)
        | HirType::Nullable(_)
        | HirType::Range(_)
        | HirType::User(_)
        | HirType::TypeParam(_)
        | HirType::Error => None,
    }
}

/// `true` for a field type the synthesised destructor releases **by itself** —
/// the shapes whose answer is the type and nothing else.
///
/// One shape is deliberately outside it: a `User` field holding a value whose
/// own type has a teardown. That answer depends on the registry, and the
/// registry is what this predicate helps build, so asking it here would be
/// circular. `synthesize_destructors` closes that loop instead — a type owns
/// heap storage if one of its fields does, *or* if one of its fields is a
/// value of a type that does — and hands the closed set back as `has_dtor`.
/// For every other shape the Some/None decision still depends only on the
/// type variant, never on `has_dtor` / `string_elems`, which shape the
/// cleanup *payload*.
pub(crate) fn is_owned_heap_field(ty: &HirType) -> bool {
    owned_field_cleanup(ty, &HashSet::new(), SlotOwnership::Borrowed, false).is_some()
}

/// The cleanup statement shape for one owned field.
#[derive(Clone, Debug)]
pub(crate) enum FieldCleanup {
    FreeArray(ArrayElementCleanup),
    RefcountDec,
    /// Single-object `HeapOwned<T>` field. The `TypeId` is the pointee's
    /// class, `None` only for a non-class pointee.
    ///
    /// A class pointee takes the `DropOwnedObject` path whether or not it has
    /// a destructor, which costs one null compare on a teardown that runs once
    /// per object and buys a single release path for a single question.
    /// Choosing the statement from "does it have a destructor" instead would
    /// key the release on the other question — the conflation this payload
    /// refuses.
    DropObject(Option<TypeId>),
    /// `HeapWeak<T>` field — release one weak reference (`WeakDec`).
    WeakDec,
    /// A `string` field this object allocated — `axle_string_free` on it.
    FreeString,
    /// A field holding a **value** whose type has a teardown of its own — a
    /// struct with owning fields. No allocation to free: the destructor runs
    /// over the field's address, in place.
    NestedValue(TypeId),
}

/// One field to release: its layout index and the cleanup shape.
pub(crate) struct OwnedField {
    pub(crate) index: u32,
    pub(crate) ty: HirType,
    pub(crate) cleanup: FieldCleanup,
}

/// The cleanup statement for one owned field: `FreeArray { self.field }`
/// for a dynamic array, `RefcountDec(self.field)` for a `Shared<U>`.
/// The `self.field` receiver is the `self` parameter — the same shape
/// `access::self_field_ref` builds for implicit field access, so
/// codegen resolves the field GEP from the layout index.
pub(crate) fn field_cleanup_stmt(
    ids: &mut NodeIdAllocator,
    class_id: TypeId,
    span: axle_diagnostics::Span,
    field: &OwnedField,
) -> HirStmt {
    let receiver = HirExpr::new(
        ids.fresh(),
        span,
        HirType::heap_owned_class(class_id),
        HirExprKind::Param(ParamId::new(0)),
    );
    field_cleanup_stmt_with_receiver(ids, receiver, class_id, span, field)
}

/// Like [`field_cleanup_stmt`] but for an arbitrary receiver expression
/// (already node-id-refreshed by the caller) instead of the implicit
/// `self` parameter. Used by the reassignment-reclaim pass to release the
/// *old* value of `receiver.field` at a `receiver.field = …` store, where
/// the receiver is the store's own receiver, not `Param(0)`.
pub(crate) fn field_cleanup_stmt_with_receiver(
    ids: &mut NodeIdAllocator,
    receiver: HirExpr,
    class_id: TypeId,
    span: axle_diagnostics::Span,
    field: &OwnedField,
) -> HirStmt {
    let field_expr = HirExpr::new(
        ids.fresh(),
        span,
        field.ty.clone(),
        HirExprKind::Field(HirFieldExpr::new(Box::new(receiver), field.index, class_id)),
    );
    match &field.cleanup {
        // The nested value's own teardown, over the field's address. A
        // destructor's `self` always crosses as a pointer, and this field is
        // storage rather than a pointer to storage.
        FieldCleanup::NestedValue(inner) => {
            let addr = HirExpr::new(
                ids.fresh(),
                span,
                HirType::heap_owned_class(*inner),
                HirExprKind::AddrOf(Box::new(field_expr)),
            );
            HirStmt::new(
                HirStmtKind::StackDtor {
                    class: *inner,
                    ptr: addr,
                },
                span,
            )
        }
        FieldCleanup::FreeString => HirStmt::new(HirStmtKind::StringFree(field_expr), span),
        FieldCleanup::FreeArray(element_cleanup) => HirStmt::new(
            HirStmtKind::FreeArray {
                ptr: field_expr,
                element_cleanup: element_cleanup.clone(),
            },
            span,
        ),
        FieldCleanup::RefcountDec => {
            let dec = HirExpr::new(
                ids.fresh(),
                span,
                HirType::Unit,
                HirExprKind::RefcountDec {
                    // Guarded, whatever the field type says. A `Shared<T>` field
                    // the constructor leaves unwritten is zeroed — hence null —
                    // by `zero_init`, and a non-nullable field type denies it.
                    // This is the same reading `DropObject` below applies with
                    // `nullable: true`, and the array walk with its per-slot
                    // null skip; it was the one release of the four that did
                    // not, so an unset `Shared` field faulted at every teardown.
                    nullability: PointerNullability::MaybeNull,
                    class_id: field.ty.peel_class_id(),
                    inner: Box::new(field_expr),
                    atomicity: Default::default(),
                },
            );
            HirStmt::new(HirStmtKind::Expression(dec), span)
        }
        // POD element → `Free`; element-with-dtor → `DropOwnedObject`
        // (calls `<class>::__dtor` then frees). `nullable: true` guards the
        // dtor+free behind `ptr != null`, matching the null-safe `Free` path
        // (`libc::free(NULL)` is a no-op): a `HeapOwned<T>` field whose ctor
        // left it unset is zero-initialised to null by `zero_init` when
        // `ctor_inits_all` is false, so an unguarded `<T>::__dtor(null)`
        // would dereference null. The guard is a no-op on a genuinely-set
        // field.
        FieldCleanup::DropObject(None) => HirStmt::new(HirStmtKind::Free(field_expr), span),
        FieldCleanup::DropObject(Some(class)) => HirStmt::new(
            HirStmtKind::DropOwnedObject {
                class_id: Some(*class),
                ptr: field_expr,
                nullable: true,
            },
            span,
        ),
        FieldCleanup::WeakDec => {
            let dec = HirExpr::new(
                ids.fresh(),
                span,
                HirType::Unit,
                HirExprKind::WeakDec(Box::new(field_expr)),
            );
            HirStmt::new(HirStmtKind::Expression(dec), span)
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_hir::ArenaId;
    use axle_hir::FnAbi;

    use super::*;
    use axle_hir::{ArraySize, FunctionSig, HirType, TypeId};

    // Which field shapes a teardown releases, asked one variant at a time.
    //
    // The match this exercises carries no `_ => None`, and that arm is how a
    // whole family of fields comes to leak: a variant nobody classified
    // answers "owns nothing", which at the only place it is read is
    // indistinguishable from a variant somebody decided owns nothing. These
    // pin both sides — every shape that must be released, and every shape
    // that must not be — so a future variant landing on the wrong side is a
    // red test rather than a silent leak or a `libc::free` of a stack
    // pointer.

    fn no_dtors() -> HashSet<TypeId> {
        HashSet::new()
    }

    fn dyn_array(elem: HirType) -> HirType {
        HirType::Array {
            elem: Box::new(elem),
            size: ArraySize::Dynamic,
        }
    }

    /// The classification, with no class carrying a destructor.
    fn cleanup(ty: &HirType) -> Option<FieldCleanup> {
        owned_field_cleanup(ty, &no_dtors(), SlotOwnership::Borrowed, false)
    }

    #[test]
    fn test_a_dynamic_array_field_is_freed_as_a_buffer() {
        assert!(matches!(
            cleanup(&dyn_array(HirType::I32)),
            Some(FieldCleanup::FreeArray(_))
        ));
    }

    #[test]
    fn test_a_shared_field_releases_one_strong_reference() {
        let ty = HirType::HeapShared(Box::new(HirType::User(TypeId::new(1))));
        assert!(matches!(cleanup(&ty), Some(FieldCleanup::RefcountDec)));
    }

    #[test]
    fn test_a_weak_field_releases_one_weak_reference() {
        // Not a strong dec: without this the weak slot never reaches zero and
        // the block a `Weak` edge exists to reclaim is leaked.
        let ty = HirType::HeapWeak(Box::new(HirType::User(TypeId::new(1))));
        assert!(matches!(cleanup(&ty), Some(FieldCleanup::WeakDec)));
    }

    #[test]
    fn test_an_owned_object_field_carries_its_pointee_class() {
        let ty = HirType::HeapOwned(Box::new(HirType::User(TypeId::new(7))));
        match cleanup(&ty) {
            Some(FieldCleanup::DropObject(Some(class))) => assert_eq!(class, TypeId::new(7)),
            other => panic!("expected DropObject carrying the class, got {other:?}"),
        }
    }

    #[test]
    fn test_an_owned_non_class_pointee_carries_no_class() {
        // `None` here says "the pointee is not a class", never "the class has
        // no destructor" -- a different question, asked of the registry.
        let ty = HirType::HeapOwned(Box::new(HirType::I32));
        assert!(matches!(cleanup(&ty), Some(FieldCleanup::DropObject(None))));
    }

    #[test]
    fn test_a_static_size_array_field_is_not_released() {
        // Stored inline: the parent's storage is its storage. Releasing it
        // would hand the allocator an interior pointer.
        let ty = HirType::Array {
            elem: Box::new(HirType::I32),
            size: ArraySize::Static(8),
        };
        assert!(cleanup(&ty).is_none());
    }

    #[test]
    fn test_a_borrowed_field_is_not_released() {
        let ty = HirType::Borrow(Box::new(dyn_array(HirType::I32)));
        assert!(cleanup(&ty).is_none(), "a borrow is not this object's");
    }

    #[test]
    fn test_a_raw_pointer_field_is_not_released() {
        assert!(cleanup(&HirType::Ptr(None)).is_none());
        assert!(cleanup(&HirType::Ptr(Some(Box::new(HirType::U8)))).is_none());
    }

    #[test]
    fn test_an_arena_field_is_not_released() {
        // The arena frees its own; a per-field release would free it twice.
        let ty = HirType::ArenaRef(Box::new(HirType::User(TypeId::new(1))), ArenaId::new(0));
        assert!(cleanup(&ty).is_none());
    }

    #[test]
    fn test_a_string_field_is_not_released_today() {
        // The open one. A `string` field may hold a literal (static storage,
        // freeing it is a crash) or a fresh allocation (not freeing it is a
        // leak), and the type does not say which. Pinned so the day a
        // per-field fact exists, this test is what has to change -- rather
        // than the behaviour changing under a match that never mentioned it.
        assert!(cleanup(&HirType::String).is_none());
    }

    #[test]
    fn test_no_scalar_field_is_ever_released() {
        for ty in [
            HirType::I8,
            HirType::I16,
            HirType::I32,
            HirType::I64,
            HirType::U8,
            HirType::U16,
            HirType::U32,
            HirType::U64,
            HirType::F32,
            HirType::F64,
            HirType::Bool,
            HirType::Char,
            HirType::Unit,
        ] {
            assert!(cleanup(&ty).is_none(), "{ty:?} owns no allocation");
        }
    }

    #[test]
    fn test_a_value_typed_field_is_not_released_by_the_parent() {
        // A `User` field is a value laid out inside the parent; whatever it
        // owns is released by its own type's teardown, not by a second one
        // filed here.
        assert!(cleanup(&HirType::User(TypeId::new(3))).is_none());
    }

    #[test]
    fn test_a_handle_shaped_field_is_not_released_here() {
        for ty in [
            HirType::Task(Box::new(HirType::I32)),
            HirType::Future(Box::new(HirType::I32)),
            HirType::Range(Box::new(HirType::I32)),
            HirType::Function(FunctionSig {
                params: Vec::new(),
                return_type: Box::new(HirType::Unit),
                is_async: false,
                is_variadic: false,
                abi: FnAbi::default(),
            }),
            HirType::TypeParam(0),
            HirType::Error,
        ] {
            assert!(cleanup(&ty).is_none(), "{ty:?} is not a released field");
        }
    }

    #[test]
    fn test_a_nullable_owner_is_not_released_through_its_wrapper() {
        // `Nullable` is a representation, not an owner: the teardown shapes
        // are chosen from the payload elsewhere. Pinned so a change here is
        // deliberate rather than incidental.
        let ty = HirType::Nullable(Box::new(dyn_array(HirType::I32)));
        assert!(cleanup(&ty).is_none());
    }

    #[test]
    fn test_a_value_field_of_an_owning_type_runs_its_teardown() {
        // The nested-owner arm: a field holding a struct that owns something
        // has no binding of its own, so the outer teardown is the only thing
        // that can reach it.
        let mut with_dtor = HashSet::new();
        with_dtor.insert(TypeId::new(4));
        let ty = HirType::User(TypeId::new(4));
        match owned_field_cleanup(&ty, &with_dtor, SlotOwnership::Borrowed, false) {
            Some(FieldCleanup::NestedValue(inner)) => assert_eq!(inner, TypeId::new(4)),
            other => panic!("expected NestedValue, got {other:?}"),
        }
        // And a value whose type owns nothing stays alone.
        assert!(cleanup(&HirType::User(TypeId::new(5))).is_none());
    }

    #[test]
    fn test_the_presence_of_a_cleanup_does_not_depend_on_the_registry() {
        // `is_owned_heap_field` asks with an empty registry and a borrowed
        // string ownership, and it must agree with the real classification
        // about *whether* a field is released. The two arguments shape the
        // payload, never its presence -- if that stops being true, a class
        // whose element type gains a destructor changes which fields are
        // released at all.
        //
        // A `User` field is the one documented exception: its answer *is* the
        // registry, which is why `synthesize_destructors` closes that loop
        // instead of asking here. It is exercised by
        // `test_a_value_field_of_an_owning_type_runs_its_teardown`.
        let mut with_dtor = HashSet::new();
        with_dtor.insert(TypeId::new(1));
        for ty in [
            dyn_array(HirType::User(TypeId::new(1))),
            dyn_array(HirType::String),
            HirType::HeapOwned(Box::new(HirType::User(TypeId::new(1)))),
            HirType::HeapShared(Box::new(HirType::User(TypeId::new(1)))),
            HirType::HeapWeak(Box::new(HirType::User(TypeId::new(1)))),
            HirType::String,
            HirType::I32,
        ] {
            let owned = owned_field_cleanup(&ty, &with_dtor, SlotOwnership::Owned, false);
            assert_eq!(
                owned.is_some(),
                is_owned_heap_field(&ty),
                "{ty:?}: presence must not depend on the registry"
            );
        }
    }

    #[test]
    fn test_an_array_of_owners_still_frees_the_buffer() {
        // Whatever the element cleanup turns out to be, the buffer itself is
        // freed -- an element walk that replaced the buffer free would leak
        // the allocation the elements sit in.
        for elem in [
            HirType::I32,
            HirType::String,
            HirType::User(TypeId::new(1)),
            HirType::HeapShared(Box::new(HirType::User(TypeId::new(1)))),
        ] {
            assert!(
                matches!(cleanup(&dyn_array(elem)), Some(FieldCleanup::FreeArray(_))),
                "a dynamic array field is freed as a buffer"
            );
        }
    }
}
