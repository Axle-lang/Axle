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

use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::naming;
use axle_hir_core::stamp::{PassId, Reason, Stamped};
use axle_hir_core::ty::HirType;

use axle_hir::program::{HirFunction, HirProgram, HirTypeDef};

use axle_sema_facts::ownership::clean_move_ins::CleanMoveIns;

use super::callee_returns::{CalleeReturns, TraitDispatch};
use super::closure_env::{compute_returns_owned_closure, ClosureEnvDrop};
use super::collectors::collect_owning_enums;
use super::enum_teardown_check;
use super::program_tables::ProgramTables;
use super::returns_fresh::{self, ReturnedStorage};
use super::unwind_owners;
use crate::error::SemanticError;
use crate::hir_analyses::ffi_string_ownership::OwnedStringFacts;
use crate::hir_analyses::memory::launch_result::ResultFacts;
use crate::hir_passes::memory::caller_reach::FieldWriters;
use crate::hir_passes::memory::drop_insertion::elements::elem_ownership::ElementTables;
use crate::hir_passes::memory::drop_insertion::elements::element_reclaim::{
    ElementProofInputs, FieldElementOwners,
};
use crate::hir_passes::memory::drop_insertion::elements::fresh_arrays::FreshArrayProducers;
use crate::hir_passes::memory::drop_insertion::elements::lent_array_params::LentArrayParams;
use crate::hir_passes::memory::drop_insertion::elements::owned_array_producers::OwnedArrayProducers;
use crate::hir_passes::memory::drop_insertion::elements::unique_array_params::UniqueArrayParams;
use crate::hir_passes::memory::drop_insertion::fields::field_plan::{FieldPlan, FieldPlanInputs};
use crate::hir_passes::memory::drop_insertion::unwind::unwind_reach::Raised;
use crate::hir_passes::memory::drop_insertion::walk::exit_retention::ExitRetention;
use crate::hir_passes::memory::slot_tables::SlotTables;

/// Every table [`ProgramTables`] lends out, and the owner of what they borrow.
pub(in super::super) struct ProgramFacts {
    /// The owned-string snapshot, which holds the callee argument-ownership
    /// facts every other table here was derived under.
    string_facts: OwnedStringFacts,
    /// What a call and a launch hand back.
    results: ResultFacts,
    fresh_arrays: FreshArrayProducers,
    field_plan: FieldPlan,
    /// The `T[]` fields whose element slots are written, never read — the
    /// evidence an element store needs before it may release what it displaces.
    element_fields: FieldElementOwners,
    /// What the program declares of its types.
    types: DeclaredTypes,
    /// The bodies a call through a trait-typed receiver may run, read by the
    /// freshness verdict and by every element proof.
    trait_dispatch: TraitDispatch,
    /// Who owns the objects arrays hold, and the call results that follow from it.
    elements: ElementVerdicts,
    returns_owned_closure: Vec<Option<ClosureEnvDrop>>,
    /// Functions with no body in this compilation.
    native_fns: HashSet<FunctionId>,
    /// Stdlib functions whose result the call did not mint: a receiver field
    /// handed back, or one of the arguments, whole.
    unminted_returns: HashSet<FunctionId>,
    /// Methods that answer a handle's registry index as a bare `i64`: the
    /// holder is out of reach of any name, so the scope withholds the release.
    raw_index_fns: HashSet<FunctionId>,
    /// What a call to each function can raise, from its declared `throws`: the
    /// callee's body is not the caller's to read.
    declared_throws: Vec<Raised>,
}

/// What the declarations of the program say of its types, before any body is read.
struct DeclaredTypes {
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
    /// `Trait` value — whose concrete class, and therefore whose
    /// destructor, is known only at run time — from a class reference carrying
    /// the same `User(TypeId)` spelling.
    trait_ids: HashSet<TypeId>,
    /// Every stdlib class whose value is a registry index. The array-element
    /// classifier needs it to tell a heap class — whose slot owns an allocation
    /// — from a handle, which stores a number.
    handle_classes: HashSet<TypeId>,
}

impl DeclaredTypes {
    fn of(program: &HirProgram) -> Self {
        let destructors = program.destructor_classes();
        let struct_values = program.type_ids_where(|def| matches!(def, HirTypeDef::Struct { .. }));
        Self {
            value_destructors: struct_values.intersection(&destructors).copied().collect(),
            trait_ids: program.type_ids_where(|def| matches!(def, HirTypeDef::Trait { .. })),
            handle_classes: program.stdlib_handle_classes.clone(),
            owning_enums: collect_owning_enums(program),
            destructors,
            struct_values,
        }
    }

    /// What the slots of an array are read against.
    fn slots<'a>(&'a self, program: &'a HirProgram) -> SlotTables<'a> {
        SlotTables {
            destructors: &self.destructors,
            traits: &self.trait_ids,
            types: &program.types,
            handle_classes: &self.handle_classes,
        }
    }
}

/// Who owns the objects the arrays of the program hold, and what a call hands back once
/// that is known.
struct ElementVerdicts {
    /// The borrowed array parameters whose body leaves every object to the caller.
    lent_arrays: LentArrayParams,
    /// The callees whose returned array's live slots they proved the caller
    /// owns — what `elem_ownership` accepts a call-initialised buffer under,
    /// and what prunes an exit's operands.
    owned_arrays: OwnedArrayProducers,
    /// The `own` array parameters every caller hands a sole owner, stamped
    /// before the walk reads them.
    unique_array_params: UniqueArrayParams,
    /// What each function hands its caller, an element taken out of an array it tears
    /// down included.
    returns_owned_fresh: Vec<ReturnedStorage>,
    /// The functions whose call verdict the solve without the taken elements
    /// proves and the refined one does not: none, unless the refinement broke
    /// the order every early reader relies on.
    lost_by_refinement: Vec<FunctionId>,
}

impl ElementVerdicts {
    /// `tables` holds the call verdicts proven so far, which count no taken element.
    ///
    /// Four proofs, each leaning on the one above: which callees keep no object of an
    /// array they borrow, which hand over an array that owns its slots, whether every
    /// caller hands an `own` array parameter such an array, and which `return arr[i]`
    /// then hands its object over. The proofs keep the early call verdicts, which prove
    /// less; every later reader takes the refined ones.
    fn of(program: &HirProgram, tables: ElementTables<'_>) -> Self {
        let lent_arrays = LentArrayParams::compute(program, tables);
        let tables = ElementTables {
            lent_arrays: &lent_arrays,
            ..tables
        };
        let owned_arrays = OwnedArrayProducers::compute(program, tables);
        let unique_array_params = UniqueArrayParams::compute(program, tables, &owned_arrays);
        let taken = unique_array_params.taken_elements(program, &tables, &owned_arrays);

        let CalleeReturns {
            facts,
            proven: early,
            dispatch,
        } = tables.callees;
        let refined = match taken.is_empty() {
            true => early.to_vec(),
            false => returns_fresh::compute_taking(program, facts, dispatch, &taken),
        };
        Self {
            lost_by_refinement: lost_by_refinement(program, early, &refined),
            returns_owned_fresh: refined,
            lent_arrays,
            owned_arrays,
            unique_array_params,
        }
    }
}

/// The functions `keep` accepts.
fn function_ids(program: &HirProgram, keep: impl Fn(&HirFunction) -> bool) -> HashSet<FunctionId> {
    program
        .functions
        .iter()
        .filter(|f| keep(f))
        .map(|f| f.id)
        .collect()
}

/// The functions `early` proves hand their result over and `refined` does not.
fn lost_by_refinement(
    program: &HirProgram,
    early: &[ReturnedStorage],
    refined: &[ReturnedStorage],
) -> Vec<FunctionId> {
    let mut lost = Vec::new();
    for ((f, early), refined) in program.functions.iter().zip(early).zip(refined) {
        if early.caller_solely_owns() && !refined.caller_solely_owns() {
            lost.push(f.id);
        }
    }
    lost
}

impl ProgramFacts {
    pub(in super::super) fn of(program: &HirProgram) -> Self {
        let string_facts = OwnedStringFacts::build(program);
        let ownership = string_facts.ownership();
        let types = DeclaredTypes::of(program);

        // Whether a call hands its result over: every proof below reads it.
        let trait_dispatch = TraitDispatch::of(program);
        let early = returns_fresh::compute(program, ownership, &trait_dispatch);
        let results =
            ResultFacts::proving(program, ownership, returns_fresh::sole_owner_fids(&early));
        let callees = CalleeReturns {
            facts: ownership,
            proven: &early,
            dispatch: &trait_dispatch,
        };
        // Before any body is rewritten: what a store takes over is asked of the
        // stores the author wrote.
        let clean_move_ins = CleanMoveIns::of(program, ownership, &callees);

        let elements = ElementVerdicts::of(
            program,
            ElementTables {
                callees,
                slots: types.slots(program),
                clean_move_ins: &clean_move_ins,
                results: results.proofs(ownership),
                // This proof is the first made: none about a lent array stands before it.
                lent_arrays: &LentArrayParams::default(),
            },
        );

        // Whether a field is single-owner, and whether its element slots can be
        // released at an overwrite.
        let writers = FieldWriters::of(program, ownership);
        let field_plan = FieldPlan::build(FieldPlanInputs {
            program,
            ownership,
            returns_owned_fresh: &elements.returns_owned_fresh,
            dispatch: &trait_dispatch,
            owned_arrays: &elements.owned_arrays,
            clean_move_ins: &clean_move_ins,
            strings: &results.strings,
            writers: &writers,
        });
        let element_fields = FieldElementOwners::of(
            ElementProofInputs {
                program,
                ownership,
                returns_fresh: &elements.returns_owned_fresh,
                dispatch: &trait_dispatch,
                owned_arrays: &elements.owned_arrays,
                clean_move_ins: &clean_move_ins,
                writers: &writers,
            },
            &types.destructors,
        );

        Self {
            fresh_arrays: FreshArrayProducers::of(program, ownership),
            returns_owned_closure: compute_returns_owned_closure(program, ownership),
            native_fns: function_ids(program, |f| f.is_native),
            unminted_returns: program.unminted_stdlib_results().collect(),
            // The member name is qualified (`SocketInputStream.rawHandle`) like
            // every method's, hence `member_name`.
            raw_index_fns: function_ids(program, |f| {
                f.member_name() == naming::HANDLE_RAW_INDEX_METHOD
            }),
            declared_throws: program
                .functions
                .iter()
                .map(|f| Raised::from_declared(&f.throws))
                .collect(),
            types,
            elements,
            field_plan,
            element_fields,
            results,
            trait_dispatch,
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
        for id in &self.elements.lost_by_refinement {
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
        for (f, storage) in functions.iter_mut().zip(&self.elements.returns_owned_fresh) {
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
        self.elements.unique_array_params.stamp(functions);
    }

    /// Stamp each constructor's raising-path owner, now that the field plan
    /// says which fields it may release.
    pub(in super::super) fn stamp_unwind_owners(
        &self,
        functions: &mut [HirFunction],
        types: &[(TypeId, HirTypeDef)],
    ) {
        unwind_owners::stamp(functions, types, &self.field_plan);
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
            destructors: &self.types.destructors,
            owning_enums: &self.types.owning_enums,
            struct_values: &self.types.struct_values,
            value_destructors: &self.types.value_destructors,
            trait_ids: &self.types.trait_ids,
            handle_classes: &self.types.handle_classes,
            trait_dispatch: &self.trait_dispatch,
            exit_retention: ExitRetention {
                facts: self.string_facts.ownership(),
                strings: &self.results.strings,
                fresh_arrays: &self.fresh_arrays,
                owned_arrays: &self.elements.owned_arrays,
            },
            owned_arrays: &self.elements.owned_arrays,
            lent_arrays: &self.elements.lent_arrays,
            returns_owned_fresh: &self.elements.returns_owned_fresh,
            returns_owned_closure: &self.returns_owned_closure,
            native_fns: &self.native_fns,
            unminted_returns: &self.unminted_returns,
            raw_index_fns: &self.raw_index_fns,
            declared_throws: &self.declared_throws,
            types,
            handle_teardowns,
            results: self.results.proofs(self.string_facts.ownership()),
        }
    }
}

#[cfg(test)]
#[path = "program_facts_tests.rs"]
mod tests;
