//! The program-level facts every body's rewrite reads, computed once.
//!
//! No single body can answer them for itself: the destructor registry, callee
//! argument ownership, which functions return a fresh object, string, closure
//! or scalar buffer, which fields are single-owner.
//!
//! Entry: the program under a shared borrow, escape analysis already run. Exit:
//! an owner of every fact, lending each body a [`ProgramTables`] of references
//! and stamping the freshness verdict codegen reads.

use std::collections::{HashMap, HashSet};

use axle_hir::{
    naming, FunctionId, HirFunction, HirProgram, HirType, HirTypeDef, PassId, Reason, Stamped,
    TypeId, TypeIndices,
};
use axle_hir_facts::ownership::reclaim::CleanMoveIns;
use axle_hir_facts::ownership::strings::OwnedStringProducers;

use super::callee_returns::TraitDispatch;
use super::closure_env::{compute_returns_owned_closure, ClosureEnvDrop};
use super::collectors::collect_owning_enums;
use super::enum_teardown_check;
use super::program_tables::ProgramTables;
use super::returns_fresh::{self, ReturnedStorage};
use super::unwind_owners;
use crate::error::SemanticError;
use crate::hir_analyses::ffi_string_ownership::OwnedStringFacts;
use crate::hir_analyses::memory::launch_result::{CalleeVerdicts, ResultProofs};
use crate::hir_passes::memory::drop_insertion::elements::element_reclaim::{
    ElementProofInputs, FieldElementOwners,
};
use crate::hir_passes::memory::drop_insertion::elements::fresh_arrays::FreshArrayProducers;
use crate::hir_passes::memory::drop_insertion::elements::owned_array_producers::{
    OwnedArrayInputs, OwnedArrayProducers,
};
use crate::hir_passes::memory::drop_insertion::elements::unique_array_params::UniqueArrayParams;
use crate::hir_passes::memory::drop_insertion::fields::field_plan::{FieldPlan, FieldPlanInputs};
use crate::hir_passes::memory::drop_insertion::unwind::unwind_reach::Raised;
use crate::hir_passes::memory::drop_insertion::walk::exit_retention::ExitRetention;

/// Every table [`ProgramTables`] lends out, and the owner of what they borrow.
pub(in super::super) struct ProgramFacts {
    /// The owned-string snapshot, which holds the callee argument-ownership
    /// facts every other table here was derived under.
    string_facts: OwnedStringFacts,
    strings: OwnedStringProducers,
    fresh_arrays: FreshArrayProducers,
    callees: CalleeVerdicts,
    field_plan: FieldPlan,
    /// The `T[]` fields whose element slots are written, never read — the
    /// evidence an element store needs before it may release what it displaces.
    element_fields: FieldElementOwners,
    /// Types with a destructor: tells `RefcountDec` from `DtorThenFree` for an
    /// array element.
    destructors: HashSet<TypeId>,
    /// Enums with an owning payload field: a local of one needs a tag-keyed
    /// payload drop at scope exit.
    owning_enums: HashSet<TypeId>,
    /// A struct local's teardown takes the local's address, where a class local
    /// holds a pointer.
    struct_values: HashSet<TypeId>,
    /// The structs that carry a teardown. A local of one is reclaimable: the
    /// local is the storage, so a re-assignment overwrites its fields and what
    /// they held loses its last name at that store.
    value_destructors: HashSet<TypeId>,
    /// Every type that names a trait. The drop classifier needs it to tell a
    /// `dyn Trait` value — whose concrete class, and therefore whose
    /// destructor, is known only at run time — from a class reference carrying
    /// the same `User(TypeId)` spelling.
    trait_ids: HashSet<TypeId>,
    /// Every stdlib class whose value is a registry index. The array-element
    /// classifier needs it to tell a heap class — whose slot owns an allocation
    /// — from a handle, which stores a number.
    handle_classes: HashSet<TypeId>,
    /// The bodies a call through a trait-typed receiver may run, read by the
    /// freshness verdict and by every element proof.
    trait_dispatch: TraitDispatch,
    returns_owned_fresh: Vec<ReturnedStorage>,
    /// The functions whose call verdict the solve without the taken elements
    /// proves and the refined one does not: none, unless the refinement broke
    /// the order every early reader relies on.
    lost_by_refinement: Vec<FunctionId>,
    returns_owned_closure: Vec<Option<ClosureEnvDrop>>,
    /// The callees whose returned array's live slots they proved the caller
    /// owns — what `elem_ownership` accepts a call-initialised buffer under,
    /// and what prunes an exit's operands.
    owned_arrays: OwnedArrayProducers,
    /// The `own` array parameters every caller hands a sole owner, stamped
    /// before the walk reads them.
    unique_array_params: UniqueArrayParams,
    /// Functions with no body in this compilation.
    native_fns: HashSet<u32>,
    /// Stdlib functions whose result the call did not mint: a receiver field
    /// handed back, or one of the arguments, whole.
    unminted_returns: HashSet<u32>,
    /// Methods that answer a handle's registry index as a bare `i64`: the
    /// holder is out of reach of any name, so the scope withholds the release.
    raw_index_fns: HashSet<u32>,
    /// What a call to each function can raise, from its declared `throws`: the
    /// callee's body is not the caller's to read.
    declared_throws: Vec<Raised>,
}

impl ProgramFacts {
    pub(in super::super) fn of(program: &HirProgram) -> Self {
        let function_ids = |keep: &dyn Fn(&HirFunction) -> bool| -> HashSet<u32> {
            program
                .functions
                .iter()
                .filter(|f| keep(f))
                .map(|f| f.id.0)
                .collect()
        };
        let string_facts = OwnedStringFacts::build(program);
        let ownership = string_facts.ownership();
        let trait_dispatch = TraitDispatch::of(program);
        let returns_owned_fresh = returns_fresh::compute(program, ownership, &trait_dispatch);
        let destructors: HashSet<TypeId> = TypeIndices::compute(program)
            .destructors
            .keys()
            .copied()
            .collect();
        let trait_ids: HashSet<TypeId> = program
            .types
            .iter()
            .filter(|(_, def)| matches!(def, HirTypeDef::Trait { .. }))
            .map(|(id, _)| *id)
            .collect();
        let struct_values: HashSet<TypeId> = program
            .types
            .iter()
            .filter(|(_, def)| matches!(def, HirTypeDef::Struct { .. }))
            .map(|(id, _)| *id)
            .collect();
        let value_destructors = struct_values.intersection(&destructors).copied().collect();
        let strings = OwnedStringProducers::build(program);
        let handle_classes = program.stdlib_handle_classes.clone();
        let callees = CalleeVerdicts::new(
            program,
            returns_fresh::sole_owner_fids(&returns_owned_fresh),
        )
        .with_future_field_launches(program, ownership, &strings);
        let results = ResultProofs {
            ownership,
            strings: &strings,
            callees: &callees,
        };

        // After `returns_fresh` (its element proof reads that verdict) and before
        // any body is rewritten: whether a call's result can enter the element
        // proof, and whether an exit may prune its operands.
        let owned_array_inputs = OwnedArrayInputs {
            facts: ownership,
            returns_fresh: &returns_owned_fresh,
            trait_dispatch: &trait_dispatch,
            has_dtor: &destructors,
            traits: &trait_ids,
            types: &program.types,
            handle_classes: &handle_classes,
            results,
        };
        let owned_arrays = OwnedArrayProducers::compute(program, owned_array_inputs);

        // After the producer verdict, which a call argument may lean on: whether
        // every caller hands an `own` array parameter a sole owner.
        let unique_array_params =
            UniqueArrayParams::compute(program, owned_array_inputs, owned_arrays.verdicts());

        // After both element verdicts: a `return arr[i]` out of an array the
        // walk will tear down hands its object over. The readers above keep the
        // earlier table, which proves less; everything below reads this one.
        let taken = unique_array_params.taken_elements(
            program,
            &owned_array_inputs,
            owned_arrays.verdicts(),
        );
        let early = returns_owned_fresh;
        let returns_owned_fresh = match taken.is_empty() {
            true => early.clone(),
            false => returns_fresh::compute_taking(program, ownership, &trait_dispatch, &taken),
        };
        let lost_by_refinement = program
            .functions
            .iter()
            .zip(early.iter().zip(&returns_owned_fresh))
            .filter(|(_, (early, refined))| {
                early.caller_solely_owns() && !refined.caller_solely_owns()
            })
            .map(|(f, _)| f.id)
            .collect();

        // Before any body is rewritten: whether a field is single-owner, and
        // whether its element slots can be released at an overwrite, are asked
        // of the stores the author wrote.
        let clean_move_ins = CleanMoveIns::of(program, ownership);
        let field_plan = FieldPlan::build(FieldPlanInputs {
            program,
            ownership,
            returns_owned_fresh: &returns_owned_fresh,
            dispatch: &trait_dispatch,
            clean_move_ins: &clean_move_ins,
            strings: &strings,
        });
        let element_fields = FieldElementOwners::of(
            ElementProofInputs {
                program,
                ownership,
                returns_fresh: &returns_owned_fresh,
                dispatch: &trait_dispatch,
                clean_move_ins: &clean_move_ins,
            },
            &destructors,
        );
        Self {
            field_plan,
            element_fields,
            strings,
            fresh_arrays: FreshArrayProducers::of(program, ownership),
            callees,
            destructors,
            owning_enums: collect_owning_enums(program),
            struct_values,
            value_destructors,
            trait_ids,
            handle_classes,
            trait_dispatch,
            returns_owned_closure: compute_returns_owned_closure(program),
            owned_arrays,
            unique_array_params,
            native_fns: function_ids(&|f| f.is_native),
            unminted_returns: program
                .stdlib_opaque_returns
                .iter()
                .chain(program.stdlib_returned_arguments.keys())
                .map(|f| f.0)
                .collect(),

            // The member name is qualified (`SocketInputStream.rawHandle`) like
            // every method's, hence `member_name`.
            raw_index_fns: function_ids(&|f| f.member_name() == naming::HANDLE_RAW_INDEX_METHOD),
            declared_throws: program
                .functions
                .iter()
                .map(|f| Raised::from_declared(&f.throws))
                .collect(),
            returns_owned_fresh,
            lost_by_refinement,
            string_facts,
        }
    }

    /// Refuse the program where the refined call verdicts lost one the early
    /// table proved: the early readers would have counted on a hand-over the
    /// walk does not honour.
    pub(in super::super) fn check_refinement(
        &self,
        program: &HirProgram,
        errors: &mut Vec<SemanticError>,
    ) {
        for id in &self.lost_by_refinement {
            let f = program.function(*id);
            errors.push(SemanticError::callee_returns_refinement_lost(
                &f.name, f.span,
            ));
        }
    }

    /// Settle the destructors' enum teardowns against the field plan taken now
    /// that the transforms have run: prune the candidates it does not prove, then
    /// refuse the program where the two still disagree.
    pub(in super::super) fn settle_enum_teardowns(
        &self,
        program: &mut HirProgram,
        errors: &mut Vec<SemanticError>,
    ) {
        enum_teardown_check::settle(
            program,
            &self.field_plan,
            self.string_facts.ownership(),
            errors,
        );
    }

    /// Stamp each function's freshness verdict, which codegen reads to mark a
    /// returned object `noalias`.
    pub(in super::super) fn stamp_return_freshness(&self, functions: &mut [HirFunction]) {
        for (f, storage) in functions.iter_mut().zip(&self.returns_owned_fresh) {
            // A declaration without a body keeps the stamp its own compilation
            // wrote: no return path was seen here to prove anything under.
            if f.is_native {
                continue;
            }
            let returns_object = matches!(f.return_type, HirType::HeapOwned(_));
            let stamp = if returns_object && storage.is_fresh_alloc() {
                Stamped::new(
                    true,
                    PassId::DropInsertion,
                    Reason::EveryReturnPathFreshAlloc,
                )
            } else {
                Stamped::conservative(false)
            };
            f.set_returns_fresh_alloc(stamp);
        }
    }

    /// Stamp each `own` array parameter's caller verdict, which the walk reads
    /// before it lets the parameter's teardown walk the slots.
    pub(in super::super) fn stamp_caller_elements(&self, functions: &mut [HirFunction]) {
        self.unique_array_params.stamp(functions);
    }

    /// Stamp each constructor's raising-path owner, now that the field plan
    /// says which fields it may release.
    pub(in super::super) fn stamp_unwind_owners(&self, functions: &mut [HirFunction]) {
        unwind_owners::stamp(functions, &self.field_plan);
    }

    /// The tables a body reads. `types` and `handle_teardowns` are the program's
    /// own fields, passed apart so the functions stay free to be borrowed mutably.
    pub(in super::super) fn tables<'a>(
        &'a self,
        types: &'a [(TypeId, HirTypeDef)],
        handle_teardowns: &'a HashMap<TypeId, FunctionId>,
    ) -> ProgramTables<'a> {
        ProgramTables {
            field_plan: &self.field_plan,
            element_fields: &self.element_fields,
            destructors: &self.destructors,
            owning_enums: &self.owning_enums,
            struct_values: &self.struct_values,
            value_destructors: &self.value_destructors,
            trait_ids: &self.trait_ids,
            handle_classes: &self.handle_classes,
            trait_dispatch: &self.trait_dispatch,
            exit_retention: ExitRetention {
                facts: self.string_facts.ownership(),
                strings: &self.strings,
                fresh_arrays: &self.fresh_arrays,
                owned_arrays: &self.owned_arrays,
            },
            owned_arrays: &self.owned_arrays,
            returns_owned_fresh: &self.returns_owned_fresh,
            returns_owned_closure: &self.returns_owned_closure,
            native_fns: &self.native_fns,
            unminted_returns: &self.unminted_returns,
            raw_index_fns: &self.raw_index_fns,
            declared_throws: &self.declared_throws,
            types,
            handle_teardowns,
            results: ResultProofs {
                ownership: self.string_facts.ownership(),
                strings: &self.strings,
                callees: &self.callees,
            },
        }
    }
}

#[cfg(test)]
#[path = "program_facts_tests.rs"]
mod tests;
