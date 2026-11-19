//! Which `own` array parameters every caller hands a buffer whose element
//! objects it alone held — the half of the element proof a callee cannot
//! answer from its own body.
//!
//! # Pipeline role
//!
//! Computed once by the program prelude, before any body is rewritten, and
//! stamped on [`HirParameter::caller_elements`](axle_hir::HirParameter) through
//! its setter. The walk reads the stamp: a stamped parameter enters the
//! callee's element proof ([`super::param_elements`]) as a candidate, and when
//! the body keeps its objects alone too, its teardown walks the slots.
//!
//! # What a call site must show
//!
//! The argument handed to the slot is one of:
//!
//! | Argument | Handed |
//! |---|---|
//! | a buffer acquired right there (an allocation, a proven producer's result) | unique |
//! | a local the caller's own element proof clears, the hand-over counted as its departure | unique |
//! | the caller's own stamped parameter, cleared the same way | forwarded |
//! | anything else, or a call under a `spawn`, or a call from a body this pass does not read | unproven |
//!
//! A slot no direct call names, or one a site outside this walk may reach
//! ([`EnumeratedCalls`]: a function value, an override, a trait slot, a
//! library build), is refused. The verdict is the kernel's
//! ([`CallerHandovers`]): one unproven caller refuses the slot for all.
//!
//! # Which way it errs
//!
//! Towards refusing: the parameter's slots are then left unwalked, a leak. A
//! wrong proof would free an object a caller still reaches.

use std::collections::{HashMap, HashSet};

use axle_hir::visitor::{walk_hir_expr, walk_hir_function, HirVisit};
use axle_hir::{
    CallerElements, FunctionId, HirCallTarget, HirExpr, HirExprKind, HirFunction, HirParameter,
    HirProgram, LocalId, ParamId,
};
use axle_hir_facts::ownership::reclaim::clean_move_in_locals;
use axle_hir_facts::ownership::retention::OwnershipFacts;

use axle_sema_kernel::ownership::{CallerHandovers, Handed, UniqueHandovers};

use crate::hir_analyses::enumerated_calls::EnumeratedCalls;
use crate::hir_analyses::memory::launch_result::AwaitedValues;

use super::appearance_modes::OwnArgs;
use super::elem_ownership::{AskedOf, ElementFacts};
use super::owned_array_producers::OwnedArrayInputs;
use super::param_elements::SoleOwners;
use super::taken_element::{TakenElement, TakenElementOwners};

/// One parameter of one function: the key the kernel solves over.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(in super::super) struct ArrayParamSlot {
    function: FunctionId,
    position: usize,
}

/// The solved verdict of every asked slot.
pub(in super::super) struct UniqueArrayParams {
    verdicts: UniqueHandovers<ArrayParamSlot>,
}

impl UniqueArrayParams {
    /// Ask every call site of every eligible slot. `owned_arrays` is the
    /// producer verdict a call argument may lean on.
    pub(in super::super) fn compute(
        program: &HirProgram,
        inputs: OwnedArrayInputs<'_>,
        owned_arrays: &[bool],
    ) -> Self {
        let slots = eligible_slots(program, &inputs, owned_arrays);
        let mut handovers = CallerHandovers::default();
        let enumerated = EnumeratedCalls::build(program);
        for slot in slots.keys() {
            if !enumerated.complete(slot.function) {
                handovers.reach_opaquely(*slot);
            }
        }
        if !slots.is_empty() {
            for caller in &program.functions {
                record_sites(caller, &slots, &inputs, owned_arrays, &mut handovers);
            }
        }
        Self {
            verdicts: handovers.solve(),
        }
    }

    /// Stamp each parameter's verdict through its one write door.
    pub(in super::super) fn stamp(&self, functions: &mut [HirFunction]) {
        for f in functions {
            let function = f.id;
            for (position, p) in f.params.iter_mut().enumerate() {
                let slot = ArrayParamSlot { function, position };
                let elements = match self.verdicts.verdict(slot).is_unique() {
                    true => CallerElements::SolelyOwned,
                    false => CallerElements::Unproven,
                };
                p.set_caller_elements(elements);
            }
        }
    }
}

impl UniqueArrayParams {
    /// The arrays each body that returns a stable object slot walks at its
    /// teardown — its locals, and its `own` parameters every caller handed a
    /// sole owner — asked the way the walk will ask them, so the verdict of
    /// such a return can count on the take-out the walk performs.
    pub(in super::super) fn taken_elements(
        &self,
        program: &HirProgram,
        inputs: &OwnedArrayInputs<'_>,
        owned_arrays: &[bool],
    ) -> TakenElementOwners {
        let mut taken = TakenElementOwners::default();
        let returning = program
            .functions
            .iter()
            .filter(|f| f.is_rewritable_body() && TakenElement::any_returned_by(f));
        for f in returning {
            let handed: Vec<ParamId> = f
                .params
                .iter()
                .enumerate()
                .filter(|(position, _)| {
                    let slot = ArrayParamSlot {
                        function: f.id,
                        position: *position,
                    };
                    self.verdicts.verdict(slot).is_unique()
                })
                .map(|(_, p)| p.id)
                .collect();
            let owners = with_element_facts(f, inputs, owned_arrays, |element| SoleOwners {
                locals: element.sole_object_owners(f),
                params: element
                    .sole_owners_with_params(f, &handed, OwnArgs::Keep)
                    .params,
            });
            taken.record(f.id, owners);
        }
        taken
    }
}

/// The element proof's inputs for one body.
fn with_element_facts<R>(
    f: &HirFunction,
    inputs: &OwnedArrayInputs<'_>,
    owned_arrays: &[bool],
    ask: impl FnOnce(ElementFacts<'_, '_>) -> R,
) -> R {
    let awaited = AwaitedValues::of(f, inputs.results);
    let clean_temps = clean_move_in_locals(f, inputs.facts);
    ask(ElementFacts {
        facts: inputs.facts,
        returns_fresh: inputs.returns_fresh,
        trait_dispatch: inputs.trait_dispatch,
        has_dtor: inputs.has_dtor,
        traits: inputs.traits,
        awaited: &awaited,
        owned_arrays,
        types: inputs.types,
        handle_classes: inputs.handle_classes,
        clean_temps: &clean_temps,
        asked_of: AskedOf::TeardownArrays,
    })
}

/// Every `own` array parameter of a free function with a body this pass
/// rewrites, whose slots owe a per-slot release, keyed to its `ParamId`.
fn eligible_slots(
    program: &HirProgram,
    inputs: &OwnedArrayInputs<'_>,
    owned_arrays: &[bool],
) -> HashMap<ArrayParamSlot, ParamId> {
    program
        .functions
        .iter()
        .filter(|f| f.is_rewritable_body() && !f.c_export && f.receiver_param().is_none())
        .filter(|f| f.params.iter().any(is_own_dynamic_array))
        .flat_map(|f| {
            with_element_facts(f, inputs, owned_arrays, |element| {
                f.params
                    .iter()
                    .enumerate()
                    .filter(|(_, p)| is_own_dynamic_array(p))
                    .filter(|(_, p)| element.asked_about(&p.ty))
                    .map(|(position, p)| {
                        let slot = ArrayParamSlot {
                            function: f.id,
                            position,
                        };
                        (slot, p.id)
                    })
                    .collect::<Vec<_>>()
            })
        })
        .collect()
}

/// `true` for an `own` parameter of a dynamic array type: the only slot whose
/// elements the callee may come to own.
fn is_own_dynamic_array(param: &HirParameter) -> bool {
    param.ownership.retains_argument() && param.ty.is_dynamic_array()
}

/// Record what every call in `caller` hands an eligible slot.
fn record_sites(
    caller: &HirFunction,
    slots: &HashMap<ArrayParamSlot, ParamId>,
    inputs: &OwnedArrayInputs<'_>,
    owned_arrays: &[bool],
    handovers: &mut CallerHandovers<ArrayParamSlot>,
) {
    let mut reaching = ReachesSlot {
        slots,
        facts: inputs.facts,
        found: false,
    };
    walk_hir_function(&mut reaching, caller);
    if !reaching.found {
        return;
    }
    let is_slot = |target: &HirCallTarget, position: usize| {
        let HirCallTarget::Function(function) = target else {
            return false;
        };
        slots.contains_key(&ArrayParamSlot {
            function: *function,
            position,
        })
    };
    let own_slots: Vec<ParamId> = slots
        .iter()
        .filter(|(slot, _)| slot.function == caller.id)
        .map(|(_, param)| *param)
        .collect();
    let readable = caller.is_rewritable_body();
    with_element_facts(caller, inputs, owned_arrays, |element| {
        let owners = match readable {
            true => {
                element.sole_owners_with_params(caller, &own_slots, OwnArgs::HandOver(&is_slot))
            }
            false => SoleOwners {
                locals: HashSet::new(),
                params: HashSet::new(),
            },
        };
        let mut sites = Sites {
            caller,
            slots,
            facts: inputs.facts,
            element: &element,
            sole_locals: &owners.locals,
            sole_params: &owners.params,
            readable,
            under_spawn: 0,
            handovers,
        };
        walk_hir_function(&mut sites, caller);
    });
}

/// Whether a body calls an eligible function at all: the caller's own element
/// proof is paid only by a body that has a site to record.
struct ReachesSlot<'s> {
    slots: &'s HashMap<ArrayParamSlot, ParamId>,
    facts: &'s OwnershipFacts,
    found: bool,
}

impl HirVisit for ReachesSlot<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Call(call) = &expr.kind {
            let callee = self.facts.resolve(&call.target).map(FunctionId);
            if callee.is_some_and(|f| self.slots.keys().any(|slot| slot.function == f)) {
                self.found = true;
            }
        }
        walk_hir_expr(self, expr);
    }
}

/// The appearance walk over one caller.
struct Sites<'s, 'e, 'a, 'b> {
    caller: &'s HirFunction,
    slots: &'s HashMap<ArrayParamSlot, ParamId>,
    facts: &'s OwnershipFacts,
    element: &'e ElementFacts<'a, 'b>,
    sole_locals: &'s HashSet<LocalId>,
    sole_params: &'s HashSet<ParamId>,
    /// Whether this body is one the proof reads; every site in another is
    /// unproven.
    readable: bool,
    /// How many `spawn`s enclose the walk: a launched call's argument crosses a
    /// frame this proof does not follow.
    under_spawn: u32,
    handovers: &'s mut CallerHandovers<ArrayParamSlot>,
}

impl Sites<'_, '_, '_, '_> {
    /// What `arg` hands a slot at a call this walk can read.
    fn handed(&self, arg: &HirExpr) -> Handed<ArrayParamSlot> {
        if !self.readable || self.under_spawn > 0 {
            return Handed::Unproven;
        }
        if self.element.acquires_a_fresh_buffer(arg) {
            return Handed::Unique;
        }
        match arg.peel_transparent().kind {
            HirExprKind::Local(id) if self.sole_locals.contains(&id) => Handed::Unique,
            HirExprKind::Param(id) if self.sole_params.contains(&id) => {
                self.caller.params.iter().position(|p| p.id == id).map_or(
                    Handed::Unproven,
                    |position| {
                        Handed::Forwarded(ArrayParamSlot {
                            function: self.caller.id,
                            position,
                        })
                    },
                )
            }
            _ => Handed::Unproven,
        }
    }

    /// Record one call: a direct call is judged argument by argument; any
    /// other spelling that reaches an eligible function refuses its slots.
    fn record_call(&mut self, target: &HirCallTarget, args: &[HirExpr]) {
        let direct = matches!(target, HirCallTarget::Function(_));
        let Some(function) = self.facts.resolve(target).map(FunctionId) else {
            return;
        };
        let reached: Vec<ArrayParamSlot> = self
            .slots
            .keys()
            .filter(|slot| slot.function == function)
            .copied()
            .collect();
        for slot in reached {
            let handed = match (direct, args.get(slot.position)) {
                (true, Some(arg)) => self.handed(arg),
                _ => Handed::Unproven,
            };
            self.handovers.record(slot, handed);
        }
    }
}

impl HirVisit for Sites<'_, '_, '_, '_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Call(call) = &expr.kind {
            self.record_call(&call.target, &call.args);
        }
        if let HirExprKind::Spawn(_) = &expr.kind {
            self.under_spawn = self.under_spawn.saturating_add(1);
            walk_hir_expr(self, expr);
            self.under_spawn = self.under_spawn.saturating_sub(1);
            return;
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
#[path = "unique_array_params_tests.rs"]
mod tests;
