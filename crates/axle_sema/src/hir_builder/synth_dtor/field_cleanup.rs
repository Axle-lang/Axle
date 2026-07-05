//! Per-field cleanup classification and statement synthesis for the
//! destructor synthesiser: maps an owned field type to its release
//! shape (`FreeArray` / `RefcountDec` / `DropObject` / `WeakDec`) and
//! builds the matching `this.field` cleanup statement. Entry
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
pub(super) fn owned_field_cleanup(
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
        // dtor-then-free it at the parent's destruction (the `TypeId` is
        // `Some` only when the element class has its own destructor, run
        // before the free). Sound by single-ownership: the field is filled
        // only by an `own` / `new` value (a borrow would be E0513), so the
        // parent dtor is the sole releaser.
        HirType::HeapOwned(inner) => Some(FieldCleanup::DropObject(
            inner.peel_class_id().filter(|c| has_dtor.contains(c)),
        )),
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
pub(super) fn is_owned_heap_field(ty: &HirType) -> bool {
    owned_field_cleanup(ty, &HashSet::new(), StringElemOwnership::Borrowed).is_some()
}

/// The cleanup statement shape for one owned field.
pub(super) enum FieldCleanup {
    FreeArray(ArrayElementCleanup),
    RefcountDec,
    /// Single-object `HeapOwned<T>` field — `libc::free` (and the
    /// element class destructor first, when the `TypeId` is `Some`).
    DropObject(Option<TypeId>),
    /// `HeapWeak<T>` field — release one weak reference (`WeakDec`).
    WeakDec,
}

/// One field to release: its layout index and the cleanup shape.
pub(super) struct OwnedField {
    pub(super) index: u32,
    pub(super) ty: HirType,
    pub(super) cleanup: FieldCleanup,
}

/// The cleanup statement for one owned field: `FreeArray { this.field }`
/// for a dynamic array, `RefcountDec(this.field)` for a `Shared<U>`.
/// The `this.field` receiver is the `self` parameter — the same shape
/// `access::self_field_ref` builds for implicit field access, so
/// codegen resolves the field GEP from the layout index.
pub(super) fn field_cleanup_stmt(
    ids: &mut NodeIdAllocator,
    class_id: TypeId,
    span: axle_diagnostics::Span,
    field: &OwnedField,
) -> HirStmt {
    let receiver = HirExpr::new(
        ids.fresh(),
        span,
        HirType::HeapOwned(Box::new(HirType::User(class_id))),
        HirExprKind::Param(ParamId::new(0)),
    );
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
                    class_id: field.ty.peel_class_id(),
                    inner: Box::new(field_expr),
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
