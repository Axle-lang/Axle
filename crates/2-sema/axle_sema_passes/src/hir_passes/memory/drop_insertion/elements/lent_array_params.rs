//! Which borrowed array parameters leave every object of the array to the caller.
//!
//! A caller releases the objects of an array it alone holds. Lending the array to a
//! function keeps that true only when the function parks none of them:
//!
//! ```text
//!  fn total(a : Node[]) : i32 { return a[0].v + a[1].v; }      lent: it only looks
//!  fn first(a : Node[]) : Node { return a[0]; }                lent: the caller follows the result
//!  fn park(a : Node[], mut h : Hold) { h.node = a[0]; }        not lent: two owners
//! ```
//!
//! The question is the one [`super::elem_ownership`] asks of an array the body made, so the
//! same walk answers it, the parameter standing in for the array
//! ([`super::param_elements`]).
//!
//! # A parameter lent on
//!
//! A body may lend the array further, to itself included. Every parameter starts out as
//! lent and one that fails is struck out, until nothing changes: a body that parks an
//! object refuses each parameter that reaches it, and a recursion that parks nothing
//! refuses none.
//!
//! # Which way it errs
//!
//! Towards refusing: a body this build did not read, a trait slot a later program can
//! fill, a function value. The caller then leaves the objects, a leak.
//!
//! Entry: the program as the author wrote it. Exit: the lent parameters.

use std::collections::HashSet;

use axle_hir_core::ids::{FunctionId, ParamId};

use axle_hir::expr::HirCallTarget;
use axle_hir::program::{HirFunction, HirProgram};

use axle_sema_facts::ownership::retention::OwnershipFacts;
use axle_sema_kernel::dataflow::iterate_to_fixpoint;

use super::appearance_modes::OwnArgs;
use super::body_values::BodyValues;
use super::elem_ownership::ElementTables;
use super::owned_array_producers::OwnedArrayProducers;
use super::param_elements::ArrayParamSlot;
use super::slot_shapes::AskedOf;

/// The array parameters whose body keeps no object of the array.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(in super::super) struct LentArrayParams {
    slots: HashSet<ArrayParamSlot>,
}

impl LentArrayParams {
    /// The lent parameters of `program`. `tables` holds the call verdicts proven so far.
    pub(in super::super) fn compute(program: &HirProgram, tables: ElementTables<'_>) -> Self {
        let borrowers: Vec<Borrower<'_>> = program
            .functions
            .iter()
            .filter(|function| function.reads_as_written())
            .filter_map(|function| Borrower::of(function, &tables))
            .collect();
        let every_slot: HashSet<ArrayParamSlot> =
            borrowers.iter().flat_map(Borrower::slots).collect();
        // Each round but the last strikes one out.
        let rounds = u32::try_from(every_slot.len()).unwrap_or(u32::MAX);
        iterate_to_fixpoint(
            Self { slots: every_slot },
            rounds.saturating_add(1),
            |assumed| Self {
                slots: borrowers
                    .iter()
                    .flat_map(|borrower| borrower.still_lent(tables, assumed))
                    .collect(),
            },
        )
        .trusted()
        .unwrap_or_default()
    }

    /// Whether a call to `target` keeps no object of the array at `position`, whichever body
    /// it runs.
    pub(in super::super) fn leaves_every_object(
        &self,
        facts: &OwnershipFacts,
        target: &HirCallTarget,
        position: usize,
    ) -> bool {
        let is_lent =
            |function: FunctionId| self.slots.contains(&ArrayParamSlot { function, position });
        match facts.bodies_of_a_trait_call(target) {
            Some(bodies) => !bodies.is_empty() && bodies.into_iter().all(is_lent),
            None => facts.resolve(target).is_some_and(is_lent),
        }
    }
}

/// A function that borrows arrays whose slots owe a release.
struct Borrower<'a> {
    function: &'a HirFunction,
    values: BodyValues<'a>,
    arrays: Vec<BorrowedArray>,
}

/// One such parameter: its place in the call, and its name in the body.
#[derive(Clone, Copy)]
struct BorrowedArray {
    slot: ArrayParamSlot,
    param: ParamId,
}

impl<'a> Borrower<'a> {
    fn of(function: &'a HirFunction, tables: &ElementTables<'a>) -> Option<Self> {
        let params = function.params.iter().enumerate();
        let arrays: Vec<BorrowedArray> = params
            .filter(|(_, param)| !param.ownership.retains_argument())
            .filter(|(_, param)| tables.slots.covers(AskedOf::TeardownArrays, &param.ty))
            .map(|(position, param)| BorrowedArray {
                slot: ArrayParamSlot {
                    function: function.id,
                    position,
                },
                param: param.id,
            })
            .collect();
        (!arrays.is_empty()).then(|| Self {
            function,
            values: BodyValues::of(function, tables.results),
            arrays,
        })
    }

    fn slots(&self) -> impl Iterator<Item = ArrayParamSlot> + '_ {
        self.arrays.iter().map(|array| array.slot)
    }

    /// The arrays of `assumed` this body parks no object of, when the parameters it lends
    /// them on to are lent as `assumed` says.
    fn still_lent(
        &self,
        tables: ElementTables<'_>,
        assumed: &LentArrayParams,
    ) -> Vec<ArrayParamSlot> {
        let arrays = self.arrays.iter().copied();
        let asked: Vec<BorrowedArray> = arrays
            .filter(|array| assumed.slots.contains(&array.slot))
            .collect();
        let params: Vec<ParamId> = asked.iter().map(|array| array.param).collect();

        let tables = ElementTables {
            lent_arrays: assumed,
            ..tables
        };
        // Which arrays a call hands back is proven after this, and leans on it.
        let producers = OwnedArrayProducers::default();
        let element = tables.element_facts(
            self.function,
            &self.values,
            &producers,
            AskedOf::TeardownArrays,
        );
        let kept_alone = element
            .sole_owners_with_params(self.function, &params, OwnArgs::Keep)
            .params;
        asked
            .into_iter()
            .filter(|array| kept_alone.contains(&array.param))
            .map(|array| array.slot)
            .collect()
    }
}

#[cfg(test)]
mod tests;
