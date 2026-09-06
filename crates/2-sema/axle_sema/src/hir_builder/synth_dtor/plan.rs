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
    CrateId, HirBlock, HirExpr, HirExprKind, HirStmt, HirStmtKind, HirType, HirTypeDef,
    NodeIdAllocator, ParamId, StringElemOwnership, TypeId,
};

use super::field_cleanup::{field_cleanup_stmt, owned_field_cleanup, OwnedField};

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

/// The destructor plan for one type definition, or `None` when it
/// needs no synthesised destructor: not a class, already declares one,
/// or has neither own heap fields to release nor an ancestor
/// destructor to chain to.
///
/// `explicit` gates the skip (never synthesise a second dtor for a
/// class that already has one); `all_dtors` drives per-element cleanup
/// classification (so a `T[]` whose element is a class getting a
/// synthesised dtor this run routes through `DtorThenFree`).
#[allow(clippy::too_many_arguments)]
pub(super) fn plan_for_class(
    tid: TypeId,
    def: &HirTypeDef,
    explicit: &HashSet<TypeId>,
    all_dtors: &HashSet<TypeId>,
    owned_string: &HashSet<(TypeId, u32)>,
    owned_strings: &HashSet<(TypeId, u32)>,
    own_from: usize,
    chain_base: Option<TypeId>,
) -> Option<DtorPlan> {
    // An `exception` shares the class dtor path — it is a heap aggregate
    // that can own heap fields (`exception E { items: i32[] }`), so it needs
    // the same field-cleanup + base-chain teardown. It is non-generic, so it
    // never hits the template skip below.
    //
    // **Exhaustive, deliberately.** A `_ =>` here answers "no teardown" for
    // every variant nobody thought about, and that answer is indistinguishable
    // from "this one owns nothing" at the only place it is read. A struct sat
    // on the wrong side of exactly such an arm: its fields' allocations were
    // never released and nothing was red. A new `HirTypeDef` must break this
    // match and be classified, which is what makes the omission impossible
    // rather than merely absent.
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
        // An enum's payload is released by `DropEnumPayload`, keyed on the
        // variant a value actually holds — a per-type destructor could not
        // know which. A trait names no storage: a value is always some
        // implementor, and that type's own teardown runs. An alias is a second
        // name for a type that answers this question itself.
        HirTypeDef::Enum { .. } | HirTypeDef::Trait { .. } | HirTypeDef::Alias { .. } => {
            return None
        }
    };
    if explicit.contains(&tid) {
        return None;
    }
    // A generic *template* (`class ArrayList<T>`, `type_params` non-empty)
    // is never instantiated as a value: only its monomorphised copies
    // (empty `type_params`, concrete `type_args`) are constructed and
    // dropped. Synthesising a dtor for the raw template would classify a
    // `T[]` field on a `TypeParam` element — a cleanup that can never run
    // — and pollute the destructor registry `drop_insertion`/escape read.
    // Skip it: the concrete instantiations still get their own dtors.
    if is_generic_template {
        return None;
    }
    // `fields` is the base-first FLATTENED layout (`prepend_base_fields`);
    // the inherited prefix (`..own_from`, the base's own flattened length)
    // is skipped — those fields belong to the chained ancestor destructor,
    // which releases them exactly once. The layout index (`i`) stays the
    // flattened one: the field GEP addresses the full object layout.
    let owned: Vec<OwnedField> = fields
        .iter()
        .enumerate()
        .skip(own_from)
        .filter_map(|(i, f)| {
            let string_elems = if owned_string.contains(&(tid, i as u32)) {
                StringElemOwnership::Owned
            } else {
                StringElemOwnership::Borrowed
            };
            let owns_string = owned_strings.contains(&(tid, i as u32));
            owned_field_cleanup(&f.ty, all_dtors, string_elems, owns_string).map(|cleanup| {
                OwnedField {
                    index: i as u32,
                    ty: f.ty.clone(),
                    cleanup,
                }
            })
        })
        .collect();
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
pub(super) fn build_body(
    ids: &mut NodeIdAllocator,
    class_id: TypeId,
    span: axle_diagnostics::Span,
    owned: &[OwnedField],
    chain_base: Option<TypeId>,
) -> HirBlock {
    let mut stmts: Vec<HirStmt> = owned
        .iter()
        .rev()
        .map(|field| field_cleanup_stmt(ids, class_id, span, field))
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
