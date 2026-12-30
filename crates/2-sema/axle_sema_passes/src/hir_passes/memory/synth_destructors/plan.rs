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

use axle_hir_core::ids::{CrateId, ParamId, TypeId};
use axle_hir_core::naming;
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{ElementOwnership, FieldSlot, HirFunctionKind, SlotOwnership};

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::{HirField, HirFunction, HirParameter, HirTypeDef, NodeIdAllocator};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

use crate::hir_passes::memory::slot_tables::SlotTables;

use super::field_cleanup::{field_cleanup_stmts, owned_field_cleanup, OwnedField};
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
    /// The destructor itself.
    ///
    /// Its receiver crosses the ABI as a pointer, like that of every method: the
    /// `StackDtor` and refcount-drop call sites pass the object's address, and a
    /// by-value parameter would mis-decode it and free garbage.
    pub(super) fn into_function(self, ids: &mut NodeIdAllocator) -> HirFunction {
        // A synthesised destructor starts with no locals; those its release
        // statements bind are the only ones it has.
        let mut minter = LocalMinter::from_seed(0);
        let body = build_body(
            ids,
            &mut minter,
            self.class_id,
            self.span,
            &self.owned,
            self.chain_base,
        );
        let mut destructor = HirFunction {
            name: naming::dtor_of(&self.class_name),
            kind: HirFunctionKind::Destructor {
                class: self.class_id,
                self_param: ParamId::new(0),
            },
            params: vec![HirParameter::self_ptr(self.class_id, self.span)],
            return_type: HirType::Unit,
            body,
            span: self.span,
            crate_id: self.crate_id,
            ..Default::default()
        };
        minter.commit_to(&mut destructor);
        destructor
    }
}

/// What the driver knows about every class, snapshotted before any dtor is
/// pushed: which classes already declare a destructor, which will have one,
/// and which fields own strings.
pub(super) struct DtorFacts<'a> {
    /// Classes that declare their own destructor.
    pub(super) explicit: &'a HashSet<TypeId>,
    /// What the slots of an array field hold. Its destructor set counts the classes
    /// that will receive one this run, so their `T[]` routes through
    /// `DtorThenFree`.
    pub(super) slots: SlotTables<'a>,
    /// `(class, field)` of every collection backing array whose elements it owns.
    pub(super) owned_string: &'a HashSet<FieldSlot>,
    /// `(class, field)` of every `string` field whose allocation it owns.
    pub(super) owned_strings: &'a HashSet<FieldSlot>,
    /// `(class, field)` of every `T[]` field some store fills with a value that
    /// is not a unique owner: its objects may also sit in another owner's slot,
    /// so the destructor must not release them.
    pub(super) shared_slots: &'a HashSet<FieldSlot>,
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
        FieldIndex::numbered(fields)
            .skip(own_from)
            .filter_map(|(index, f)| {
                let key = FieldSlot { origin: tid, index };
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
                    self.slots,
                    ElementOwnership {
                        strings,
                        objects,
                        // No field proof reaches a `T[][]`'s inner buffers.
                        buffers: SlotOwnership::Borrowed,
                    },
                    self.owned_strings.contains(&key),
                )
                .map(|cleanup| OwnedField {
                    index,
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
        // a value holds. A trait names no storage (a declarer's own teardown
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
    if owned.is_empty() && chain_base.is_none() {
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
fn build_body(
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
