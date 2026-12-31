//! What the destructor of one type is, when sema writes it.
//!
//! ```text
//!  __dtor(self) ─► release each own field, last declared first ─► the nearest ancestor's __dtor
//! ```
//!
//! Pipeline role: [`PlannedTeardowns`](super::planned) asks for every plan before the first
//! destructor is pushed. Entry: the [`TeardownSet`]. Exit: a [`DtorPlan`] per type of the set
//! that declares no destructor.

use axle_diagnostics::Span;
use axle_hir_core::ids::{CrateId, ParamId, TypeId};
use axle_hir_core::naming;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::HirFunctionKind;

use axle_hir::build::{HeldValue, Release};
use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirParameter, HirTypeDef, NodeIdAllocator};
use axle_hir::stmt::{HirBlock, HirStmt};

use super::class_crates::ClassCrates;
use super::field_cleanup::{field_cleanup_stmts, OwnedField};
use super::field_teardown::FieldTeardowns;
use super::teardown_set::TeardownSet;
use crate::hir_passes::LocalMinter;

/// The one parameter of a destructor: the object.
const RECEIVER: ParamId = ParamId::new(0);

/// A type that needs a destructor, with everything its body is built from: the program is
/// borrowed again, for writing, by the time it is.
pub(super) struct DtorPlan {
    pub(super) class_id: TypeId,
    class_name: String,
    span: Span,
    /// The fields it releases, in the order they are declared.
    pub(super) owned: Vec<OwnedField>,
    /// The nearest ancestor whose destructor does something.
    chain_base: Option<TypeId>,
    crate_id: CrateId,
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
        let body = self.body(ids, &mut minter);
        let mut destructor = HirFunction {
            name: naming::dtor_of(&self.class_name),
            kind: HirFunctionKind::Destructor {
                class: self.class_id,
                self_param: RECEIVER,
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

    /// The derived class releases before its base, the reverse of how they were built.
    ///
    /// `minter` names the locals a field release binds, such as the copy an enum is read from.
    fn body(&self, ids: &mut NodeIdAllocator, minter: &mut LocalMinter) -> HirBlock {
        let last_first = self.owned.iter().rev();
        let mut stmts: Vec<HirStmt> = last_first
            .flat_map(|field| field_cleanup_stmts(ids, minter, self.class_id, self.span, field))
            .collect();
        if let Some(base) = self.chain_base {
            let chain = destructor_on_self(ids, self.class_id, RECEIVER, base, self.span);
            stmts.push(chain);
        }
        HirBlock::new(stmts, self.span)
    }
}

/// What a plan is decided from, read before any destructor is pushed.
pub(super) struct DtorFacts<'a> {
    pub(super) teardowns: &'a TeardownSet,
    /// How each field is released. An array of a class that receives its destructor in this
    /// run is released through it.
    pub(super) fields: FieldTeardowns<'a>,
    pub(super) crates: &'a ClassCrates,
}

impl DtorFacts<'_> {
    /// The plan of every destructor this run writes, in type order.
    pub(super) fn plans(&self) -> Vec<DtorPlan> {
        let types = self.fields.program.types.iter();
        types
            .filter_map(|(class, def)| self.plan_of(*class, def))
            .collect()
    }

    /// The plan of `class`, or `None` when it needs no destructor of ours.
    ///
    /// - It declares one: a class has a single destructor.
    /// - It is outside the teardown set. A type inside it with nothing to release still gets
    ///   an empty one, which the teardown by runtime class calls.
    /// - It still waits for its type arguments: it is never a value, and no teardown can
    ///   release a field typed by a parameter.
    fn plan_of(&self, class: TypeId, def: &HirTypeDef) -> Option<DtorPlan> {
        let is_ours = self.teardowns.all().contains(&class)
            && !self.teardowns.explicit().contains(&class)
            && !self.fields.program.is_open_generic(class);
        if !is_ours {
            return None;
        }
        let (name, fields, span) = match def {
            HirTypeDef::Class {
                name, fields, span, ..
            }
            | HirTypeDef::Exception {
                name, fields, span, ..
            }
            | HirTypeDef::Struct {
                name, fields, span, ..
            } => (name, fields, *span),
            // A value of an enum is released by the variant it holds, a trait names no
            // storage, and an alias is a second name for a type that answers itself.
            HirTypeDef::Enum { .. } | HirTypeDef::Trait { .. } | HirTypeDef::Alias { .. } => {
                return None;
            }
        };
        let own_from = self.teardowns.own_fields_from(class);
        Some(DtorPlan {
            class_id: class,
            class_name: name.clone(),
            span,
            owned: self.fields.of_own_fields(class, fields, own_from),
            chain_base: self.teardowns.nearest_base_with_destructor(class),
            crate_id: self.crates.crate_of(class),
        })
    }
}

/// `StackDtor { class: destroyed, ptr: this }`: the destructor of exactly
/// `destroyed` on the object `this` points at. It is the ancestor's at the end of
/// a destructor, and the object's own class where a teardown has asked for it.
///
/// `StackDtor` frees nothing: the releasing site still owns the allocation, and
/// each destructor of the chain releases only its own fields, so every field is
/// freed exactly once. `destroyed` must have a destructor, or receive one in this
/// run: codegen's `lower_stack_dtor` errors on a missing registry entry.
pub(super) fn destructor_on_self(
    ids: &mut NodeIdAllocator,
    class_id: TypeId,
    self_param: ParamId,
    destroyed: TypeId,
    span: Span,
) -> HirStmt {
    let this = HirExpr::new(
        ids.fresh(),
        span,
        HirType::heap_owned_class(class_id),
        HirExprKind::Param(self_param),
    );
    Release::ObjectInPlace(destroyed).statement_over(HeldValue::unproven(this), ids, span)
}
