//! The enum teardowns a destructor body carries as candidates, and the late
//! step that keeps only the ones the field plan proves.
//!
//! Pipeline role: [`super::run`] writes every enum teardown it may need as a
//! candidate (`let copy = self.f; DropEnumPayload(copy)`, the copy a
//! [`LocalRole::FieldReleaseCopy`]); `drop_insertion` solves the field plan once
//! the transforms have run, [`prune`]s the candidates the plan does not prove and
//! [`TeardownClaims::verify`]s what is left against it.
//!
//! Entry: destructor bodies as `synth_destructors` wrote them. Exit: a body whose enum
//! teardowns are exactly the fields the plan proves sole-held.
//!
//! # Why a candidate is recognised by its role
//!
//! The role is a property of the binding the synthesiser minted; the spelling of
//! its name proves nothing, and an author's `let` can never carry it. Pruning
//! deletes the two statements and leaves the local on the function, because ids
//! are append-only: an unread local is harmless, renumbering is not.
//!
//! # Which way it errs
//!
//! A candidate the plan refuses is deleted, which leaks the payload and never
//! frees it under a live copy. A candidate that survives a refusal, or a proven
//! field no destructor tears down, is reported by [`TeardownClaims::verify`]
//! instead of reaching codegen.

use std::collections::HashSet;

use axle_hir_core::ids::{LocalId, ParamId, TypeId};
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::verdict::{FieldSlot, HirFunctionKind, LocalRole};

use axle_hir::expr::HirExprKind;
use axle_hir::program::{HirFunction, HirProgram, HirTypeDef};
use axle_hir::stmt::{HirStmt, HirStmtKind, HirVariableDecl};

use axle_sema_facts::ownership::retention::OwnershipFacts;
use axle_sema_ownership::decide::{FieldClaimCheck, FieldClaims};

use super::explicit_tail::FieldsKeptByBody;

/// The enum fields among `fields` whose holder can be a value: not a generic
/// template, not an instance typed over its enclosing template's parameters.
/// Such a holder never receives a destructor body, so a proof about it has no
/// teardown to agree with.
pub(crate) fn proven_teardowns(
    program: &HirProgram,
    fields: impl IntoIterator<Item = FieldSlot>,
) -> FieldClaims<TypeId, FieldIndex> {
    let mut proven = FieldClaims::new();
    for FieldSlot {
        origin: holder,
        index,
    } in fields
    {
        if holder_can_be_a_value(program, holder) {
            proven.claim_field(holder, index);
        }
    }
    proven
}

fn holder_can_be_a_value(program: &HirProgram, holder: TypeId) -> bool {
    if program.class_is_abstract_instance(holder) {
        return false;
    }
    match program.type_def(holder) {
        HirTypeDef::Class { type_params, .. } | HirTypeDef::Struct { type_params, .. } => {
            type_params.is_empty()
        }
        HirTypeDef::Exception { .. } => true,
        HirTypeDef::Enum { .. } | HirTypeDef::Trait { .. } | HirTypeDef::Alias { .. } => false,
    }
}

/// One enum teardown a destructor body carries: the copy it binds and the field
/// the copy reads.
struct Candidate {
    local: LocalId,
    holder: TypeId,
    index: FieldIndex,
}

/// The part of a candidate a destructor statement can be: the `let` that binds
/// the copy, or the teardown of the copy.
enum CandidatePart<'a> {
    Copy(&'a HirVariableDecl),
    Teardown(LocalId),
}

impl<'a> CandidatePart<'a> {
    /// The part `stmt` can be, before its local is matched against the
    /// candidates. Enumerated with no wildcard: a new statement kind has to say
    /// whether it can carry a candidate.
    fn of(stmt: &'a HirStmt) -> Option<Self> {
        match &stmt.kind {
            HirStmtKind::VariableDecl(decl) => Some(CandidatePart::Copy(decl)),
            HirStmtKind::DropEnumPayload { storage, .. } => {
                storage.local().map(CandidatePart::Teardown)
            }
            HirStmtKind::Free(_)
            | HirStmtKind::DropOwnedObject { .. }
            | HirStmtKind::DropTraitObject { .. }
            | HirStmtKind::FreeArray { .. }
            | HirStmtKind::ReclaimSlot { .. }
            | HirStmtKind::StringFree(_)
            | HirStmtKind::MutexDestroy(_)
            | HirStmtKind::CloseStdlibHandle { .. }
            | HirStmtKind::CancelFutureHandle { .. }
            | HirStmtKind::StackDtor { .. }
            | HirStmtKind::DropArray { .. }
            | HirStmtKind::DropClosureEnv { .. }
            | HirStmtKind::SuperCall(_)
            | HirStmtKind::Synchronized(_)
            | HirStmtKind::ArrayFill(_)
            | HirStmtKind::ArrayCopy(_)
            | HirStmtKind::ArrayMove(_)
            | HirStmtKind::Expression(_)
            | HirStmtKind::Return(_)
            | HirStmtKind::If(_)
            | HirStmtKind::While(_)
            | HirStmtKind::DoWhile(_)
            | HirStmtKind::ForLoop(_)
            | HirStmtKind::ForOf(_)
            | HirStmtKind::Break
            | HirStmtKind::Continue
            | HirStmtKind::Throw(_)
            | HirStmtKind::TryCatch(_)
            | HirStmtKind::Defer(_)
            | HirStmtKind::Block(_)
            | HirStmtKind::LeaveTry(_)
            | HirStmtKind::NestedItem(_)
            | HirStmtKind::Error => None,
        }
    }

    /// The local the part binds or tears down.
    fn local(&self) -> LocalId {
        match self {
            CandidatePart::Copy(decl) => decl.local,
            CandidatePart::Teardown(local) => *local,
        }
    }
}

/// The candidates among `destructor`'s statements, in order: a copy bound to a
/// [`LocalRole::FieldReleaseCopy`] whose initialiser reads a field.
fn candidates(destructor: &HirFunction) -> Vec<Candidate> {
    let copies = destructor.locals_in_role(LocalRole::FieldReleaseCopy);
    if copies.is_empty() {
        return Vec::new();
    }
    destructor
        .body
        .stmts
        .iter()
        .filter_map(|stmt| {
            let CandidatePart::Copy(decl) = CandidatePart::of(stmt)? else {
                return None;
            };
            if !copies.contains(&decl.local) {
                return None;
            }
            let HirExprKind::Field(field) = &decl.init.as_ref()?.peel_casts().kind else {
                return None;
            };
            Some(Candidate {
                local: decl.local,
                holder: field.origin,
                index: field.index,
            })
        })
        .collect()
}

/// `true` for the two statements of a candidate over one of `locals`.
fn is_candidate_statement(stmt: &HirStmt, locals: &HashSet<LocalId>) -> bool {
    CandidatePart::of(stmt).is_some_and(|part| locals.contains(&part.local()))
}

/// `true` for a destructor whose candidates this compilation settles. A body
/// compiled elsewhere (`carried_body`) had its teardowns proved by its own
/// compilation, and the drop walk skips it too: [`prune`] leaves it alone and
/// [`TeardownClaims::of`] does not hold it against this plan.
fn settles_its_candidates_here(destructor: &HirFunction) -> bool {
    !destructor.carried_body
}

/// Delete every candidate teardown whose field `proven` does not hold.
pub(crate) fn prune(program: &mut HirProgram, proven: &FieldClaims<TypeId, FieldIndex>) {
    for destructor in &mut program.functions {
        if destructor.kind.destructor_class().is_none() || !settles_its_candidates_here(destructor)
        {
            continue;
        }
        let refused: HashSet<LocalId> = candidates(destructor)
            .into_iter()
            .filter(|candidate| !proven.holds(&candidate.holder, &candidate.index))
            .map(|candidate| candidate.local)
            .collect();
        if refused.is_empty() {
            continue;
        }
        destructor
            .body
            .stmts
            .retain(|stmt| !is_candidate_statement(stmt, &refused));
    }
}

/// The enum fields the destructors of a program tear down.
pub(crate) struct TeardownClaims {
    claims: FieldClaims<TypeId, FieldIndex>,
}

impl TeardownClaims {
    /// The claims of `program`'s destructors: every candidate still in a body
    /// this compilation settles, every proven candidate of a carried one, and
    /// every proven field an author's `drop()` keeps, whose fate is then the
    /// author's and not a release left out.
    pub(crate) fn of(
        program: &HirProgram,
        ownership: &OwnershipFacts,
        proven: &FieldClaims<TypeId, FieldIndex>,
    ) -> Self {
        let mut claims = FieldClaims::new();
        for destructor in &program.functions {
            let HirFunctionKind::Destructor { class, self_param } = destructor.kind else {
                continue;
            };
            let settled_here = settles_its_candidates_here(destructor);
            for candidate in candidates(destructor) {
                if settled_here || proven.holds(&candidate.holder, &candidate.index) {
                    claims.claim_field(candidate.holder, candidate.index);
                }
            }
            for index in kept_by_author(destructor, self_param, ownership) {
                if proven.holds(&class, &index) {
                    claims.claim_field(class, index);
                }
            }
        }
        TeardownClaims { claims }
    }

    /// Compare the claims with the plan's `proven` fields, both ways.
    pub(crate) fn verify(
        &self,
        proven: &FieldClaims<TypeId, FieldIndex>,
    ) -> FieldClaimCheck<TypeId, FieldIndex> {
        self.claims.verify(proven)
    }
}

/// The fields of `self` an explicit destructor's body names beyond a read
/// through them, or none for a body compiled elsewhere.
fn kept_by_author(
    destructor: &HirFunction,
    self_param: ParamId,
    ownership: &OwnershipFacts,
) -> HashSet<FieldIndex> {
    let compiled_here = !destructor.is_native
        && destructor.link_symbol.is_none()
        && !destructor.is_template_body
        && !destructor.carried_body;
    match compiled_here {
        true => FieldsKeptByBody::of(destructor, self_param, ownership),
        false => HashSet::new(),
    }
}

#[cfg(test)]
#[path = "enum_teardown_tests.rs"]
pub(crate) mod tests;
