//! Which enum payloads hold an array whose objects may belong to somebody else.
//!
//! ```text
//!  let k = new Card[2];                 let d = Deal::Full(k);
//!  k[0] = new Card(5);                       │  the enum releases the array when it dies:
//!  k[1] = h.cards[0];                        ▼  may it release what the slots hold?
//!                                       not k[1]: `h` still holds it
//! ```
//!
//! The teardown of an enum belongs to its type, so one array that shares an object refuses
//! the payload for every value of the enum. Two things are asked, body by body:
//!
//! | In the body | Must show |
//! |---|---|
//! | `Deal::Full(value)` | every array `value` may be is the only holder of its objects |
//! | `Deal::Full(a) => …` | `a`, the array read back, still is when the arm ends |
//!
//! Both are the proof a teardown asks (`elem_ownership.rs`), of a copy of the body where an
//! array that leaves whole is gone (`bindings::doors_taken_out`): it takes its objects along.
//!
//! An array read out of one payload and given to another is as good as the payload it comes
//! from, so a refusal follows it there ([`Reach`]).
//!
//! Entry: bodies as written, `HirParameter::caller_elements` stamped. Exit: the refused
//! payloads, for `HirProgram::set_shared_payload_arrays`. Errs towards refusing: the
//! objects are then left, where a wrong proof would release them twice.

use std::collections::{HashMap, HashSet};
use std::mem;

use axle_hir_core::ids::{HirNodeId, LocalId, ParamId, TypeId};
use axle_hir_core::positions::{FieldIndex, VariantIndex};
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::CallerElements;

use axle_hir::build::ParamRename;
use axle_hir::expr::{HirExpr, HirExprKind, HirMatchArm};
use axle_hir::pattern::HirPattern;
use axle_hir::program::{HirFunction, HirProgram, HirTypeDef, PayloadField};
use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};

use axle_sema_ownership::reach::Reach;

use crate::hir_analyses::enumerated_calls;
use crate::hir_passes::memory::drop_insertion::program::program_tables::ProgramTables;
use crate::hir_passes::LocalMinter;

use super::appearance_modes::{OwnArgs, Returns};
use super::kept_arrays;

/// The payloads whose array may hold an object another owner releases.
pub(in super::super) fn shared_payload_arrays(
    program: &HirProgram,
    tables: &ProgramTables<'_>,
) -> HashSet<PayloadField> {
    let asked = asked_payloads(program, tables);
    if asked.is_empty() {
        return asked;
    }
    // A library does not see the values its users build.
    if !enumerated_calls::is_final_binary(program) {
        return asked;
    }

    let mut verdicts = PayloadVerdicts::default();
    for function in &program.functions {
        let passages = Passages::of(function, &asked);
        if !passages.is_empty() {
            verdicts.judge(passages, tables);
        }
    }
    verdicts.given_on.closure_of(verdicts.refused)
}

/// Every payload that is an array whose slots each owe a release.
fn asked_payloads(program: &HirProgram, tables: &ProgramTables<'_>) -> HashSet<PayloadField> {
    let slots = tables.slots();
    program
        .types
        .iter()
        .flat_map(|(ty, def)| payloads_declared_by(*ty, def))
        .filter(|(_, ty)| slots.release_what_each_holds(ty))
        .map(|(payload, _)| payload)
        .collect()
}

/// Every payload of `def`, with its type. A type that is no enum declares none.
fn payloads_declared_by(enum_ty: TypeId, def: &HirTypeDef) -> Vec<(PayloadField, &HirType)> {
    let HirTypeDef::Enum { variants, .. } = def else {
        return Vec::new();
    };
    let mut payloads = Vec::new();
    for (variant, declared) in VariantIndex::numbered(variants) {
        for (field, ty) in FieldIndex::numbered(&declared.fields) {
            let payload = PayloadField {
                enum_ty,
                variant,
                field,
            };
            payloads.push((payload, ty));
        }
    }
    payloads
}

#[derive(Default)]
struct PayloadVerdicts {
    refused: HashSet<PayloadField>,
    /// `payload → the payloads` an array read out of it may be given to.
    given_on: Reach<PayloadField>,
}

impl PayloadVerdicts {
    /// Judge what one body gives to payloads and reads back from them.
    fn judge(&mut self, passages: Passages<'_>, tables: &ProgramTables<'_>) {
        let given = passages.filled.iter().map(|(payload, _)| *payload);
        let given: HashSet<PayloadField> = given.collect();
        for payload in passages.read.values() {
            self.given_on.record(*payload, given.iter().copied());
        }

        // The stdlib build already decided what such a body releases.
        if !passages.body.reads_as_written() {
            self.refused.extend(given);
            self.refused.extend(passages.read.into_values());
            return;
        }

        let owners = passages.sole_owners(tables);
        for (array, payload) in &passages.read {
            if !owners.contains(array) {
                self.refused.insert(*payload);
            }
        }
        kept_arrays::with_teardown_proof(&passages.body, tables, |proof| {
            let is_owned = |value: &HirExpr| match value.reads_local_under_casts() {
                Some(array) => owners.contains(&array),
                None => proof.acquires_a_fresh_buffer(value),
            };
            for (payload, value) in &passages.filled {
                if !is_owned(value) {
                    self.refused.insert(*payload);
                }
            }
        });
    }
}

/// The arrays that enter a payload or come back from one in a body.
struct Passages<'a> {
    asked: &'a HashSet<PayloadField>,
    /// The body without the values that passed. An `own` array parameter every caller gave
    /// a sole owner reads as a local here, like any other array.
    body: HirFunction,
    /// The locals standing for those parameters.
    own_params: HashSet<LocalId>,
    /// What each payload was built with, one entry per value a choice may yield.
    filled: Vec<(PayloadField, HirExpr)>,
    /// The name a pattern gives the array of a payload.
    read: HashMap<LocalId, PayloadField>,
}

impl<'a> Passages<'a> {
    fn of(function: &HirFunction, asked: &'a HashSet<PayloadField>) -> Self {
        let mut passages = Passages {
            asked,
            body: function.clone(),
            own_params: HashSet::new(),
            filled: Vec::new(),
            read: HashMap::new(),
        };
        passages.name_own_params();
        let mut body = mem::take(&mut passages.body.body);
        passages.visit_block(&mut body);
        passages.body.body = body;
        passages
    }

    fn is_empty(&self) -> bool {
        self.filled.is_empty() && self.read.is_empty()
    }

    fn name_own_params(&mut self) {
        let mut minter = LocalMinter::for_function(&self.body);
        let mut onto: HashMap<ParamId, LocalId> = HashMap::new();
        for param in &self.body.params {
            if param.is_own_dynamic_array() && param.caller_elements == CallerElements::SolelyOwned
            {
                let name = param.name.clone();
                let local = minter.fresh(|_| name, param.ty.clone(), self.body.span);
                onto.insert(param.id, local);
            }
        }
        self.own_params = onto.values().copied().collect();
        minter.commit_to(&mut self.body);
        let rename = ParamRename {
            onto: &onto,
            receiver: None,
        };
        rename.apply(&mut self.body.body);
    }

    /// The arrays that are the only holder of their objects, wherever they stay.
    fn sole_owners(&self, tables: &ProgramTables<'_>) -> HashSet<LocalId> {
        let named = self.filled.iter();
        let given = named.filter_map(|(_, value)| value.reads_local_under_casts());
        let read_back = self.read.keys().copied();
        let seeded: HashSet<LocalId> = self.own_params.iter().copied().chain(read_back).collect();
        let names: HashSet<LocalId> = seeded.iter().copied().chain(given).collect();

        kept_arrays::owners_without_doors(&self.body, tables, &names, |proof, kept| {
            proof.owners(kept, Returns::HandOver, &seeded, OwnArgs::Keep)
        })
    }

    /// Take out of `value` every array it may be, and note each as given to `payload`.
    fn note_filled(&mut self, payload: PayloadField, value: &mut HirExpr) {
        for_each_array_out(value, &mut |array| {
            let taken = HirExpr::new(
                HirNodeId::SYNTHETIC,
                array.span,
                array.ty.clone(),
                HirExprKind::NullLiteral,
            );
            self.filled.push((payload, mem::replace(array, taken)));
        });
    }

    /// Note the arrays `arm` names, and take them out where the arm hands one on as its
    /// own value (`Deal::Full(a) => a`).
    fn note_read(&mut self, arm: &mut HirMatchArm) {
        let HirPattern::EnumVariant {
            enum_ty,
            variant_index,
            bindings,
            ..
        } = &arm.pattern
        else {
            return;
        };
        let payload_at = |field: FieldIndex| PayloadField {
            enum_ty: *enum_ty,
            variant: *variant_index,
            field,
        };
        for (field, local) in bindings {
            let payload = payload_at(*field);
            if self.asked.contains(&payload) {
                self.read.insert(*local, payload);
            }
        }
        for_each_array_out(&mut arm.body, &mut |array| {
            let named = array.reads_local_under_casts();
            if named.is_some_and(|local| self.read.contains_key(&local)) {
                array.kind = HirExprKind::NullLiteral;
            }
        });
    }
}

impl HirVisitMut for Passages<'_> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        if let HirExprKind::Match(asked) = &mut expr.kind {
            for arm in &mut asked.arms {
                self.note_read(arm);
            }
        }
        if let HirExprKind::EnumCtor {
            enum_ty,
            variant_index,
            payload,
            ..
        } = &mut expr.kind
        {
            let (enum_ty, variant) = (*enum_ty, *variant_index);
            for (position, value) in payload.iter_mut().enumerate() {
                let filled = PayloadField {
                    enum_ty,
                    variant,
                    field: FieldIndex::at(position),
                };
                if self.asked.contains(&filled) {
                    self.note_filled(filled, value);
                }
            }
        }
        walk_hir_expr_mut(self, expr);
    }
}

/// Run `visit` on every array `value` may be: the end of each branch of a choice, and the
/// tail of a block. An array literal is one array, whatever its slots hold.
fn for_each_array_out(value: &mut HirExpr, visit: &mut impl FnMut(&mut HirExpr)) {
    let is_literal = matches!(
        value.kind,
        HirExprKind::ArrayInit(_) | HirExprKind::HeapArrayInit { .. }
    );
    match value.value_children_mut() {
        Some(branches) if !is_literal => {
            for branch in branches {
                for_each_array_out(branch, visit);
            }
        }
        Some(_) | None => visit(value),
    }
}

#[cfg(test)]
#[path = "payload_arrays_tests.rs"]
mod tests;
