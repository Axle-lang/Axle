//! Per-field cleanup classification and statement synthesis for the
//! destructor synthesiser: maps an owned field type to its release
//! shape (`FreeArray` / `RefcountDec` / `DropObject` / `WeakDec`) and
//! builds the matching `self.field` cleanup statement. Entry
//! invariant: the field index is the flattened layout index; exit
//! invariant: the emitted statement releases exactly that field, and
//! `is_owned_heap_field` stays in lockstep with `owned_field_cleanup`.

use std::collections::HashSet;

use axle_hir::{
    ArrayElementCleanup, ArraySize, HirExpr, HirExprKind, HirFieldExpr, HirStmt, HirStmtKind,
    HirType, NodeIdAllocator, ParamId, StringElemOwnership, TypeId,
};

/// `true` for a field whose value owns a heap allocation this pass
/// knows how to release. The element cleanup of an owned `T[]` reuses
/// the shared [`ArrayElementCleanup::classify`] so a synthesised dtor
/// and a local's scope-exit cleanup release the same element shape.
///
/// `string_elems` gates the `string[]` field: a collection backing array
/// stamped element-owning at instantiation passes
/// [`StringElemOwnership::Owned`] (each live slot is `FreeString`d); a
/// plain user `string[]` field passes [`StringElemOwnership::Borrowed`]
/// and its elements are left alone.
pub(crate) fn owned_field_cleanup(
    ty: &HirType,
    has_dtor: &HashSet<TypeId>,
    string_elems: StringElemOwnership,
) -> Option<FieldCleanup> {
    match ty {
        HirType::Array {
            size: ArraySize::Dynamic,
            elem,
        } => Some(FieldCleanup::FreeArray(ArrayElementCleanup::classify(
            elem,
            |c| has_dtor.contains(&c),
            string_elems,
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
        _ => None,
    }
}

/// `true` for a field type the synthesised destructor releases. Defined
/// as "does [`owned_field_cleanup`] classify it?" so the `all_dtors`
/// membership test (which drives element-cleanup classification) and the
/// actual per-field cleanup cannot drift: the Some/None decision depends
/// only on the type variant, not on `has_dtor` / `string_elems` (those
/// shape the cleanup *payload*, never its presence).
pub(crate) fn is_owned_heap_field(ty: &HirType) -> bool {
    owned_field_cleanup(ty, &HashSet::new(), StringElemOwnership::Borrowed).is_some()
}

/// The cleanup statement shape for one owned field.
#[derive(Clone)]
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
                    nullability: axle_hir::PointerNullability::MaybeNull,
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
