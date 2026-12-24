//! Per-field cleanup classification and statement synthesis for the
//! destructor synthesiser: maps an owned field type to its release
//! shape (`FreeArray` / `RefcountDec` / `DropObject` / `WeakDec` /
//! `EnumPayload`) and builds the matching `self.field` cleanup statements.
//!
//! Entry invariant: the field index is the flattened layout index; exit
//! invariant: the emitted statements release exactly that field, and
//! [`is_owned_heap_field`] answers as [`owned_field_cleanup`] does for every
//! shape the type alone decides; the two registry-dependent shapes (a value
//! with a teardown, an owning enum) are the exceptions its doc names.

use std::collections::HashSet;

use axle_common::Mutability;
use axle_hir_core::ids::{ParamId, TypeId};
use axle_hir_core::naming;
use axle_hir_core::ty::{ArraySize, ElementClassFacts, HirType};
use axle_hir_core::verdict::{
    ArrayElementCleanup, ElementOwnership, LocalRole, PointerNullability,
};

use axle_hir::expr::{HirExpr, HirExprKind, HirFieldExpr};
use axle_hir::program::{HirTypeDef, NodeIdAllocator};
use axle_hir::stmt::{HirStmt, HirStmtKind, HirVariableDecl, ReleasedStorage};

use crate::hir_passes::LocalMinter;

/// The release owed by a field whose value owns a heap allocation this pass
/// knows how to perform, `None` for a field that owns nothing.
///
/// The element cleanup of an owned `T[]` reuses
/// the shared [`ArrayElementCleanup::classify_with`] so a synthesised dtor
/// and a local's scope-exit cleanup release the same element shape — including
/// a `Trait[]` field, whose slots are released by the trait's tag dispatch.
///
/// `elements.strings` gates the `string[]` field: a collection backing array
/// stamped element-owning at instantiation passes `SlotOwnership::Owned`
/// (each live slot is `FreeString`d); a plain user `string[]` field passes
/// `SlotOwnership::Borrowed` and its elements are left alone.
///
/// `elements.objects` is the proof that no slot of the field also sits in
/// another owner's: [`super::shared_slots::fields_with_shared_slots`] withholds
/// it from a field some store fills with a value that is not a unique owner,
/// and the walk then frees the buffer and abandons the objects (a leak, never a
/// second `free`).
pub(crate) fn owned_field_cleanup(
    ty: &HirType,
    has_dtor: &HashSet<TypeId>,
    trait_ids: &HashSet<TypeId>,
    types: &[(TypeId, HirTypeDef)],
    handle_classes: &HashSet<TypeId>,
    elements: ElementOwnership,
    owns_string: bool,
) -> Option<FieldCleanup> {
    match ty {
        HirType::Array {
            size: ArraySize::Dynamic,
            elem,
        } => Some(FieldCleanup::FreeArray(
            ArrayElementCleanup::classify_with_facts(
                elem,
                ElementClassFacts {
                    has_dtor: |c| has_dtor.contains(&c),
                    is_trait: |id| trait_ids.contains(&id),
                    is_heap_class: |id| axle_hir::program::is_heap_class(types, handle_classes, id),
                    is_struct_value: |id| axle_hir::program::is_struct_value(types, id),
                },
                elements,
            ),
        )),

        // `T | null` over an owned buffer, an object or a handle owns what `T`
        // owns while it is not null; every release below skips a null (the
        // strong decrement is `MaybeNull`, the weak one returns on null), so an
        // emptied field costs the teardown nothing. Left out, a nullable handle
        // was never released: a parent's `child : Shared<Child> | null` kept the
        // child alive past the parent.
        HirType::Nullable(inner)
            if matches!(
                inner.as_ref(),
                HirType::HeapOwned(_)
                    | HirType::HeapShared(_)
                    | HirType::HeapWeak(_)
                    | HirType::Array {
                        size: ArraySize::Dynamic,
                        ..
                    }
            ) =>
        {
            owned_field_cleanup(
                inner,
                has_dtor,
                trait_ids,
                types,
                handle_classes,
                elements,
                owns_string,
            )
        }
        HirType::HeapShared(_) => Some(FieldCleanup::RefcountDec),

        // A single-object `HeapOwned<T>` field owns one allocation (filled only
        // by `own`/`new`): released at the parent's destruction, the class dtor
        // first. The payload is the pointee's class, `None` only when it is not
        // a class — never "no destructor", which the member registry answers.
        HirType::HeapOwned(inner) => Some(FieldCleanup::DropObject(inner.peel_class_id())),

        // A `Weak<T>` field releases one weak reference at the parent's
        // destruction (`axle_weak_decrement`) — NOT a strong dec. Without
        // it the weak slot never reaches zero and the refcount block leaks,
        // defeating the cycle-break a `Weak` edge exists to provide.
        HirType::HeapWeak(_) => Some(FieldCleanup::WeakDec),

        // Everything below owns nothing this teardown could release, named rather than
        // swept into a `_`: that arm answers "no release" for variants nobody considered,
        // indistinguishable at the read site from "owns nothing". A static-size array lives
        // inline; `Borrow` / `Ptr` / `ArenaRef` / `Vec` name storage somebody else releases.
        HirType::Array {
            size: ArraySize::Static(_),
            ..
        }
        | HirType::Borrow(_)
        | HirType::Ptr(_)
        | HirType::ArenaRef(..)
        | HirType::Vec { .. } => None,

        // A `string` field is the one shape the type cannot answer: it holds a
        // literal (a release is a crash) or a fresh allocation (no release is a
        // leak). `owns_string` carries what the program stores into it.
        HirType::String if owns_string => Some(FieldCleanup::FreeString),
        HirType::String => None,

        // A field holding a **value** of a type with a teardown — a struct with
        // owning fields. Laid out inside this object, so there is no allocation to
        // free and no pointer to follow: the teardown runs over the field's address.
        // Without this arm the inner value has no binding, so no scope exit reaches it.
        HirType::User(tid) if has_dtor.contains(tid) => Some(FieldCleanup::NestedValue(*tid)),

        // A field holding an enum whose payload owns a resource: an inline value
        // with no allocation of its own, released by its tag. Whether this object
        // is the payload's only holder is not the type's to say: the teardown is
        // written as a candidate and the field plan prunes the unproven ones.
        HirType::User(tid) if axle_hir::program::is_owning_enum(types, *tid) => {
            Some(FieldCleanup::EnumPayload(*tid))
        }

        // Scalars, `Unit`, a tuple of them, a function value, a `Future` handle,
        // a `Range`, a `Nullable` over anything the arms above do not name, a
        // `User` value with no teardown (a payload-free enum included),
        // a `TypeParam` in an uninstantiated template, and the error type: none is
        // heap this object owns.
        HirType::Bounded { .. }
        | HirType::I8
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
        | HirType::Future(_)
        | HirType::Nullable(_)
        | HirType::Range(_)
        | HirType::User(_)
        | HirType::TraitObject { .. }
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
/// An enum field is the same kind of exception: whether its payload owns
/// anything is the type table's answer, so [`super::teardown_set::TeardownSet`]
/// counts it by [`axle_hir::program::HirProgram::holds_owning_enum`] and the field plan decides later which
/// teardowns stay.
/// For every other shape the Some/None decision still depends only on the
/// type variant, never on `has_dtor` / `string_elems`, which shape the
/// cleanup *payload*.
pub(crate) fn is_owned_heap_field(ty: &HirType) -> bool {
    owned_field_cleanup(
        ty,
        &HashSet::new(),
        &HashSet::new(),
        &[],
        &HashSet::new(),
        ElementOwnership::default(),
        false,
    )
    .is_some()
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
    /// A field holding an enum **value** whose payload owns a resource. The enum
    /// is inline, so the release is the tag-keyed payload teardown over a bound
    /// copy of the field's value (`DropEnumPayload` reads a local). The `TypeId`
    /// is the enum.
    EnumPayload(TypeId),
}

impl FieldCleanup {
    /// `true` for the shape whose release is only sound when the program proves
    /// the field's payload has no second holder.
    pub(crate) fn is_enum_payload(&self) -> bool {
        matches!(self, FieldCleanup::EnumPayload(_))
    }
}

/// One field to release: its layout index and the cleanup shape.
pub(crate) struct OwnedField {
    pub(crate) index: u32,
    pub(crate) ty: HirType,
    pub(crate) cleanup: FieldCleanup,
}

/// The cleanup statements for one owned field: `FreeArray { self.field }`
/// for a dynamic array, `RefcountDec(self.field)` for a `Shared<U>`, a bound
/// copy followed by its tag-keyed payload release for an enum.
///
/// The `self.field` receiver is the `self` parameter — the same shape
/// `access::self_field_ref` builds for implicit field access, so
/// codegen resolves the field GEP from the layout index. `minter` mints the
/// copy an enum release binds, and its locals belong to the function the
/// statements land in.
pub(crate) fn field_cleanup_stmts(
    ids: &mut NodeIdAllocator,
    minter: &mut LocalMinter,
    class_id: TypeId,
    span: axle_diagnostics::Span,
    field: &OwnedField,
) -> Vec<HirStmt> {
    let receiver = HirExpr::new(
        ids.fresh(),
        span,
        HirType::heap_owned_class(class_id),
        HirExprKind::Param(ParamId::new(0)),
    );
    field_cleanup_stmts_with_receiver(ids, minter, receiver, class_id, span, field)
}

/// Like [`field_cleanup_stmts`] but for an arbitrary receiver expression
/// (already node-id-refreshed by the caller) instead of the implicit
/// `self` parameter: the explicit destructor's tail names its own `self`
/// parameter, and a store that overwrites a field releases the old value
/// through the receiver the store named.
pub(crate) fn field_cleanup_stmts_with_receiver(
    ids: &mut NodeIdAllocator,
    minter: &mut LocalMinter,
    receiver: HirExpr,
    class_id: TypeId,
    span: axle_diagnostics::Span,
    field: &OwnedField,
) -> Vec<HirStmt> {
    let field_expr = HirExpr::new(
        ids.fresh(),
        span,
        field.ty.clone(),
        HirExprKind::Field(HirFieldExpr::new(Box::new(receiver), field.index, class_id)),
    );
    match &field.cleanup {
        FieldCleanup::EnumPayload(enum_ty) => {
            enum_payload_release(minter, field_expr, *enum_ty, span)
        }
        FieldCleanup::FreeArray(_)
        | FieldCleanup::RefcountDec
        | FieldCleanup::DropObject(_)
        | FieldCleanup::WeakDec
        | FieldCleanup::FreeString
        | FieldCleanup::NestedValue(_) => {
            vec![field_cleanup_stmt_over(ids, field_expr, span, field)]
        }
    }
}

/// `let copy = <held>; DropEnumPayload(copy)`: the tag-keyed release reads a
/// local, so the enum value is bound first. The copy is not a second owner; its
/// release is this statement and nothing registers another, because the
/// declaration reads a field place the container owns.
fn enum_payload_release(
    minter: &mut LocalMinter,
    held: HirExpr,
    enum_ty: TypeId,
    span: axle_diagnostics::Span,
) -> Vec<HirStmt> {
    let ty = held.ty.clone();
    let local = minter.fresh_in_role(
        naming::field_release_temp,
        ty.clone(),
        span,
        LocalRole::FieldReleaseCopy,
    );
    let declaration = HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local,
            name: naming::field_release_temp(local),
            ty,
            init: Some(held),
            mutability: Mutability::Immutable,
        }),
        span,
    );
    let release = HirStmtKind::DropEnumPayload {
        storage: ReleasedStorage::Local(local),
        enum_ty,
    };
    vec![declaration, HirStmt::new(release, span)]
}

/// The cleanup statement for one owned field's value, read through `field_expr`: the
/// field place itself, or a snapshot of what it held.
///
/// A snapshot lets the release run after the store that displaced the value,
/// so the value being stored is computed, and the field rebound, while the old
/// one is still alive and no longer the field's.
///
/// An enum field's release is keyed on a local, so `field_expr` has to be the
/// snapshot local's read; any other operand is evaluated and left, which leaks
/// and never releases twice.
pub(crate) fn field_cleanup_stmt_over(
    ids: &mut NodeIdAllocator,
    field_expr: HirExpr,
    span: axle_diagnostics::Span,
    field: &OwnedField,
) -> HirStmt {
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
                    // Guarded whatever the field type says: `zero_init` zeroes a
                    // `Shared<T>` the constructor leaves unwritten, so an unguarded
                    // decrement would release through null. `DropObject` below and
                    // the array walk read the same way.
                    nullability: PointerNullability::MaybeNull,
                    class_id: field.ty.peel_class_id(),
                    last_drop: Default::default(),
                    inner: Box::new(field_expr),
                    atomicity: Default::default(),
                },
            );
            HirStmt::new(HirStmtKind::Expression(dec), span)
        }

        // POD element → `Free`; element-with-dtor → `DropOwnedObject` (calls `<class>::__dtor`
        // then frees). `nullable: true` guards the dtor+free, matching the null-safe
        // `Free` path: an unset `HeapOwned<T>` field is zeroed by `zero_init`, so an
        // unguarded dtor would deref null.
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
        FieldCleanup::EnumPayload(enum_ty) => match field_expr.reads_local() {
            Some(local) => HirStmt::new(
                HirStmtKind::DropEnumPayload {
                    storage: ReleasedStorage::Local(local),
                    enum_ty: *enum_ty,
                },
                span,
            ),
            None => HirStmt::new(HirStmtKind::Expression(field_expr), span),
        },
    }
}

#[cfg(test)]
mod tests {
    use axle_hir_core::ids::{ArenaId, TypeId};
    use axle_hir_core::ty::{ArraySize, FnAbi, FunctionSig, HirType};
    use axle_hir_core::verdict::SlotOwnership;

    use axle_hir::program::HirEnumVariant;

    use super::*;

    // Which field shapes a teardown releases, asked one variant at a time. The
    // match carries no `_ => None`: that arm is how a family of fields comes to
    // leak, a variant nobody classified answering "owns nothing"
    // indistinguishably from one somebody decided owns nothing. These pin both
    // sides — must-release and must-not — so a misclassified variant goes red.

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
        owned_field_cleanup(
            ty,
            &no_dtors(),
            &HashSet::new(),
            &[],
            &HashSet::new(),
            ElementOwnership::default(),
            false,
        )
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
        // The open one. A `string` field may hold a literal (freeing crashes) or a fresh
        // allocation (not freeing leaks), and the type does not say which. Pinned so the day a
        // per-field fact exists, this test is what changes rather than the behaviour.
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
            HirType::Future(Box::new(HirType::I32)),
            HirType::Range(Box::new(HirType::I32)),
            HirType::Function(FunctionSig {
                params: Vec::new(),
                return_type: Box::new(HirType::Unit),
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
    fn test_a_nullable_buffer_field_is_released_like_the_buffer() {
        // The type is the contract that the field may be empty; the release
        // skips a null, so the teardown is the buffer's own.
        let ty = HirType::Nullable(Box::new(dyn_array(HirType::I32)));
        assert!(matches!(cleanup(&ty), Some(FieldCleanup::FreeArray(_))));
    }

    /// A nullable handle is released like the handle: a `Shared<Child> | null`
    /// left out kept the child alive past every parent.
    #[test]
    fn test_a_nullable_shared_field_is_released_like_the_handle() {
        let shared = HirType::HeapShared(Box::new(HirType::User(TypeId::new(1))));
        let ty = HirType::Nullable(Box::new(shared));
        assert!(matches!(cleanup(&ty), Some(FieldCleanup::RefcountDec)));
    }

    #[test]
    fn test_a_nullable_weak_field_is_released_like_the_weak_handle() {
        let weak = HirType::HeapWeak(Box::new(HirType::User(TypeId::new(1))));
        let ty = HirType::Nullable(Box::new(weak));
        assert!(matches!(cleanup(&ty), Some(FieldCleanup::WeakDec)));
    }

    #[test]
    fn test_a_nullable_scalar_field_owns_nothing() {
        let ty = HirType::Nullable(Box::new(HirType::I32));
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
        match owned_field_cleanup(
            &ty,
            &with_dtor,
            &HashSet::new(),
            &[],
            &HashSet::new(),
            ElementOwnership::default(),
            false,
        ) {
            Some(FieldCleanup::NestedValue(inner)) => assert_eq!(inner, TypeId::new(4)),
            other => panic!("expected NestedValue, got {other:?}"),
        }
        // And a value whose type owns nothing stays alone.
        assert!(cleanup(&HirType::User(TypeId::new(5))).is_none());
    }

    /// A one-entry type table holding an enum at index 0, whose single variant
    /// carries `payload`.
    fn enum_table(payload: HirType) -> Vec<(TypeId, HirTypeDef)> {
        let span = axle_diagnostics::Span::new(0, 1);
        vec![(
            TypeId::new(0),
            HirTypeDef::Enum {
                name: "Slot".into(),
                backing: HirType::I32,
                variants: vec![HirEnumVariant {
                    name: "Full".into(),
                    fields: vec![payload],
                    discriminant: 0,
                    span,
                }],
                traits: Vec::new(),
                methods: Vec::new(),
                span,
            },
        )]
    }

    fn cleanup_in(ty: &HirType, types: &[(TypeId, HirTypeDef)]) -> Option<FieldCleanup> {
        owned_field_cleanup(
            ty,
            &no_dtors(),
            &HashSet::new(),
            types,
            &HashSet::new(),
            ElementOwnership::default(),
            false,
        )
    }

    #[test]
    fn test_an_owning_enum_field_releases_its_payload_by_tag() {
        let types = enum_table(HirType::String);
        match cleanup_in(&HirType::User(TypeId::new(0)), &types) {
            Some(FieldCleanup::EnumPayload(enum_ty)) => assert_eq!(enum_ty, TypeId::new(0)),
            other => panic!("expected EnumPayload, got {other:?}"),
        }
    }

    #[test]
    fn test_a_scalar_payload_enum_field_owns_nothing() {
        let types = enum_table(HirType::I32);
        assert!(cleanup_in(&HirType::User(TypeId::new(0)), &types).is_none());
    }

    #[test]
    fn test_a_nullable_enum_field_is_not_released() {
        // The payload release is keyed on the bare enum type; a `Slot | null`
        // field is left to leak rather than released through a wrong shape.
        let types = enum_table(HirType::String);
        let ty = HirType::Nullable(Box::new(HirType::User(TypeId::new(0))));
        assert!(cleanup_in(&ty, &types).is_none());
    }

    #[test]
    fn test_an_enum_field_release_binds_a_copy_and_drops_it_by_tag() {
        let span = axle_diagnostics::Span::new(0, 1);
        let mut ids = NodeIdAllocator::new(0);
        let mut minter = LocalMinter::from_seed(0);
        let field = OwnedField {
            index: 0,
            ty: HirType::User(TypeId::new(0)),
            cleanup: FieldCleanup::EnumPayload(TypeId::new(0)),
        };
        let stmts = field_cleanup_stmts(&mut ids, &mut minter, TypeId::new(5), span, &field);
        let [declaration, release] = stmts.as_slice() else {
            panic!("a bound copy and its drop, got {} statements", stmts.len());
        };
        let HirStmtKind::VariableDecl(copy) = &declaration.kind else {
            panic!("the copy is declared first");
        };
        assert!(
            matches!(
                copy.init.as_ref().map(|init| &init.kind),
                Some(HirExprKind::Field(_))
            ),
            "the copy reads the field place"
        );
        assert!(
            matches!(
                &release.kind,
                HirStmtKind::DropEnumPayload { storage, enum_ty }
                    if storage.local() == Some(copy.local) && *enum_ty == TypeId::new(0)
            ),
            "the drop is keyed on the copy and the enum"
        );
        let mut locals = Vec::new();
        minter.append_to(&mut locals);
        let [minted] = locals.as_slice() else {
            panic!("the copy is the one local minted, got {}", locals.len());
        };
        assert_eq!(minted.id, copy.local);
        assert_eq!(minted.role, LocalRole::FieldReleaseCopy);
    }

    #[test]
    fn test_a_non_enum_field_release_is_one_statement() {
        let span = axle_diagnostics::Span::new(0, 1);
        let mut ids = NodeIdAllocator::new(0);
        let mut minter = LocalMinter::from_seed(0);
        let field = OwnedField {
            index: 0,
            ty: HirType::String,
            cleanup: FieldCleanup::FreeString,
        };
        let stmts = field_cleanup_stmts(&mut ids, &mut minter, TypeId::new(5), span, &field);
        assert_eq!(stmts.len(), 1);
    }

    #[test]
    fn test_the_presence_of_a_cleanup_does_not_depend_on_the_registry() {
        // `is_owned_heap_field` asks with an empty registry and a borrowed string
        // ownership, and must agree with the real classification about *whether* a
        // field is released — the arguments shape the payload, never its presence.
        // A `User` field is the one exception: its answer *is* the registry, which
        // is why `synthesize_destructors` closes that loop instead of asking here
        // (`test_a_value_field_of_an_owning_type_runs_its_teardown`).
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
            let owned = owned_field_cleanup(
                &ty,
                &with_dtor,
                &HashSet::new(),
                &[],
                &HashSet::new(),
                ElementOwnership {
                    strings: SlotOwnership::Owned,
                    objects: SlotOwnership::Owned,
                    buffers: SlotOwnership::Owned,
                },
                false,
            );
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
