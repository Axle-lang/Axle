//! What one class's synthesised destructor is.
//!
//! Pipeline role: [`super::run`] decides *which* classes get a destructor and
//! drives the mutable phase that pushes them; this file answers, for one
//! class, whether it needs one and what its body is. Entry: a class's
//! definition and the facts the driver snapshotted under a shared borrow.
//! Exit: a [`DtorPlan`], or `None` when the class owes no teardown.
//!
//! Split from the driver because the two are read for different questions —
//! "when does this pass run and over what" against "what does one destructor
//! contain" — and the second is where every ownership decision the pass makes
//! is written down.

use std::collections::HashSet;

use axle_hir::{
    CrateId, ElementOwnership, HirBlock, HirExpr, HirExprKind, HirField, HirStmt, HirStmtKind,
    HirType, HirTypeDef, NodeIdAllocator, ParamId, SlotOwnership, TypeId,
};

use super::field_cleanup::{
    field_cleanup_stmts, is_owning_enum_value, owned_field_cleanup, OwnedField,
};
use crate::hir_passes::memory::drop_insertion::EnumFieldOwners;
use crate::hir_passes::LocalMinter;

/// A class that needs a synthesised destructor, with everything the
/// body builder needs — collected under a shared borrow of the
/// program, then drained once the mutable `push_function` phase
/// begins.
pub(super) struct DtorPlan {
    pub(super) class_id: TypeId,
    pub(super) class_name: String,
    pub(super) span: axle_diagnostics::Span,
    pub(super) owned: Vec<OwnedField>,
    /// Nearest ancestor with a destructor — invoked on the same object
    /// pointer after this class's own fields are released. `None` for
    /// a chain root.
    pub(super) chain_base: Option<TypeId>,
    /// Crate the class belongs to, so the synthesised dtor is mangled
    /// like every other symbol of a dependency crate. `HirTypeDef::Class`
    /// carries no crate id, so it is read from any function bound to the
    /// class (method / ctor / static); [`CrateId::ROOT`] when the class
    /// exposes none (a heap-field class with no functions — degenerate,
    /// and ROOT keeps the single-crate behaviour unchanged).
    pub(super) crate_id: CrateId,
}

impl DtorPlan {
    /// The `(holder, field index)` of every enum field this destructor releases
    /// by payload.
    pub(super) fn released_enum_fields(&self) -> impl Iterator<Item = (TypeId, u32)> + '_ {
        released_enum_fields_of(self.class_id, &self.owned)
    }
}

/// The enum fields among `owned`, keyed by their `holder`.
pub(super) fn released_enum_fields_of(
    holder: TypeId,
    owned: &[OwnedField],
) -> impl Iterator<Item = (TypeId, u32)> + '_ {
    owned
        .iter()
        .filter(|field| field.cleanup.is_enum_payload())
        .map(move |field| (holder, field.index))
}

/// What the driver knows about every class, snapshotted before any dtor is
/// pushed: which classes already declare a destructor, which will have one,
/// and which fields own strings.
pub(super) struct DtorFacts<'a> {
    /// Classes that declare their own destructor.
    pub(super) explicit: &'a HashSet<TypeId>,
    /// Classes that declare or will receive one; drives per-element cleanup
    /// classification, so a `T[]` of a class getting a synthesised dtor this run
    /// routes through `DtorThenFree`.
    pub(super) all_dtors: &'a HashSet<TypeId>,
    /// `(class, field)` of every collection backing array whose elements it owns.
    pub(super) owned_string: &'a HashSet<(TypeId, u32)>,
    /// `(class, field)` of every `string` field whose allocation it owns.
    pub(super) owned_strings: &'a HashSet<(TypeId, u32)>,
    /// Every type that names a trait: a `dyn Trait[]` field releases its slots
    /// through the trait's run-time dispatch, so its element type must be read
    /// as a trait and not as an opaque `User`.
    pub(super) trait_ids: &'a HashSet<TypeId>,
    /// `(class, field)` of every `T[]` field some store fills with a value that
    /// is not a unique owner: its objects may also sit in another owner's slot,
    /// so the destructor must not release them.
    pub(super) shared_slots: &'a HashSet<(TypeId, u32)>,
    /// The fields holding an enum whose payload the holder alone owns: the only
    /// enum fields a destructor releases.
    pub(super) enum_owners: &'a EnumFieldOwners,
    /// The program's type table and stdlib handle set, so an element cleanup
    /// tells a heap class from an inline struct/enum or a handle.
    pub(super) types: &'a [(TypeId, HirTypeDef)],
    pub(super) handle_classes: &'a HashSet<TypeId>,
}

impl DtorFacts<'_> {
    /// The cleanup of every field of `tid`, from `own_from` on, that owns what
    /// it holds — the statements a destructor releases the class's own fields
    /// with, whoever wrote the rest of it.
    ///
    /// `fields` is the base-first flattened layout: the inherited prefix
    /// (`..own_from`) belongs to the chained ancestor destructor, which releases
    /// those fields once. The index stays the flattened one for the GEP.
    pub(super) fn owned_fields(
        &self,
        tid: TypeId,
        fields: &[HirField],
        own_from: usize,
    ) -> Vec<OwnedField> {
        fields
            .iter()
            .enumerate()
            .skip(own_from)
            .filter_map(|(i, f)| {
                let key = (tid, i as u32);
                let strings = if self.owned_string.contains(&key) {
                    SlotOwnership::Owned
                } else {
                    SlotOwnership::Borrowed
                };
                let objects = if self.shared_slots.contains(&key) {
                    SlotOwnership::Borrowed
                } else {
                    SlotOwnership::Owned
                };
                owned_field_cleanup(
                    &f.ty,
                    self.all_dtors,
                    self.trait_ids,
                    self.types,
                    self.handle_classes,
                    ElementOwnership { strings, objects },
                    self.owned_strings.contains(&key),
                )
                .filter(|cleanup| {
                    !cleanup.is_enum_payload() || self.enum_owners.contains(tid, i as u32)
                })
                .map(|cleanup| OwnedField {
                    index: i as u32,
                    ty: f.ty.clone(),
                    cleanup,
                })
            })
            .collect()
    }
}

/// The destructor plan for one type definition, or `None` when it
/// needs no synthesised destructor: not a class, already declares one,
/// or has neither own heap fields to release nor an ancestor
/// destructor to chain to.
///
/// `facts.explicit` gates the skip: never synthesise a second dtor for a class
/// that already has one.
pub(super) fn plan_for_class(
    facts: &DtorFacts<'_>,
    tid: TypeId,
    def: &HirTypeDef,
    own_from: usize,
    chain_base: Option<TypeId>,
) -> Option<DtorPlan> {
    let explicit = facts.explicit;
    // An `exception` shares the class dtor path — a heap aggregate that can
    // own heap fields (`exception E { items: i32[] }`), so it needs the same
    // field-cleanup + base-chain teardown. Non-generic, so it never hits the
    // template skip below.
    //
    // **Exhaustive, deliberately.** A `_ =>` would answer "no teardown" for a
    // variant nobody considered, indistinguishable at the read site from "owns
    // nothing" — a struct on the wrong side leaks silently. A new `HirTypeDef`
    // must break this match and be classified.
    let (name, fields, span, is_generic_template) = match def {
        HirTypeDef::Class {
            name,
            fields,
            span,
            type_params,
            ..
        } => (name, fields, span, !type_params.is_empty()),
        HirTypeDef::Exception {
            name, fields, span, ..
        } => (name, fields, span, false),
        // A struct is a value with no base and no header, and its fields can
        // own. The teardown runs where the value dies — a local's scope exit —
        // through the same `StackDtor` a stack-promoted class uses.
        HirTypeDef::Struct {
            name,
            fields,
            span,
            type_params,
            ..
        } => (name, fields, span, !type_params.is_empty()),
        // An enum's payload is released by `DropEnumPayload` keyed on the variant
        // a value holds. A trait names no storage (an implementor's own teardown
        // runs); an alias is a second name for a type that answers itself.
        HirTypeDef::Enum { .. } | HirTypeDef::Trait { .. } | HirTypeDef::Alias { .. } => {
            return None;
        }
    };
    if explicit.contains(&tid) {
        return None;
    }
    // A generic *template* (`type_params` non-empty) is never instantiated as a
    // value — only its monomorphised copies are. Synthesising a dtor for the raw
    // template would classify a `T[]` field on a `TypeParam` element, a cleanup
    // that can never run, and pollute the destructor registry. Skip it.
    if is_generic_template {
        return None;
    }
    let owned = facts.owned_fields(tid, fields, own_from);
    // `TeardownSet` registers a destructor for a class holding an owning enum
    // before any pass has proved the holder alone owns its payload, so the plan
    // must exist even when that proof leaves `owned` empty.
    let holds_enum_candidate = fields
        .iter()
        .skip(own_from)
        .any(|field| is_owning_enum_value(facts.types, &field.ty));
    if owned.is_empty() && chain_base.is_none() && !holds_enum_candidate {
        return None;
    }
    Some(DtorPlan {
        class_id: tid,
        class_name: name.clone(),
        span: *span,
        owned,
        chain_base,
        // Overwritten in `run` once `program` is in scope (`plan_for_class`
        // holds no program handle); ROOT is the single-crate fallback.
        crate_id: CrateId::ROOT,
    })
}

/// Build the destructor body: one cleanup statement per owned field,
/// in reverse declaration order (LIFO, mirroring scope-exit cleanup),
/// then the base-destructor chain call — derived releases before base,
/// mirroring construction order.
///
/// `minter` mints the locals a field release binds (an enum's copy); they belong
/// to the destructor the block becomes the body of.
pub(super) fn build_body(
    ids: &mut NodeIdAllocator,
    minter: &mut LocalMinter,
    class_id: TypeId,
    span: axle_diagnostics::Span,
    owned: &[OwnedField],
    chain_base: Option<TypeId>,
) -> HirBlock {
    let mut stmts: Vec<HirStmt> = owned
        .iter()
        .rev()
        .flat_map(|field| field_cleanup_stmts(ids, minter, class_id, span, field))
        .collect();
    if let Some(base) = chain_base {
        stmts.push(base_dtor_chain_stmt(
            ids,
            class_id,
            ParamId::new(0),
            base,
            span,
        ));
    }
    HirBlock::new(stmts, span)
}

/// `StackDtor { class: base, ptr: this }` — invoke the nearest
/// ancestor's destructor on the same object pointer. `StackDtor` is
/// dtor-only (no free): the releasing site that invoked the
/// most-derived dtor still owns the allocation, and each dtor in the
/// chain releases only its own fields, so every field is freed exactly
/// once. Only emitted when the base has (or receives this run) a
/// registered destructor — codegen's `lower_stack_dtor` errors on a
/// missing registry entry.
pub(super) fn base_dtor_chain_stmt(
    ids: &mut NodeIdAllocator,
    class_id: TypeId,
    self_param: ParamId,
    base: TypeId,
    span: axle_diagnostics::Span,
) -> HirStmt {
    let this = HirExpr::new(
        ids.fresh(),
        span,
        HirType::heap_owned_class(class_id),
        HirExprKind::Param(self_param),
    );
    HirStmt::new(
        HirStmtKind::StackDtor {
            class: base,
            ptr: this,
        },
        span,
    )
}
