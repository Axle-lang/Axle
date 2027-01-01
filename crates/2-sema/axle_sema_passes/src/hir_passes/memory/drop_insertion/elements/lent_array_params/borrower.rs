//! One function that borrows arrays, and the objects its body leaves in them.
//!
//! Entry: a body as the author wrote it, and the parameters assumed lent so far. Exit: the
//! ones this body parks no object of, under that assumption.

use axle_hir_core::ids::ParamId;

use axle_hir::program::{HirFunction, HirParameter, HirProgram};

use super::super::appearance_modes::OwnArgs;
use super::super::body_values::BodyValues;
use super::super::elem_ownership::ElementTables;
use super::super::owned_array_producers::OwnedArrayProducers;
use super::super::param_elements::ArrayParamSlot;
use super::super::slot_shapes::AskedOf;
use super::LentArrayParams;

/// A function that borrows arrays whose slots owe a release.
pub(super) struct Borrower<'a> {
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
    /// The borrowers of `program` whose body can be read.
    pub(super) fn all_of(program: &'a HirProgram, tables: &ElementTables<'a>) -> Vec<Self> {
        let readable = program.functions.iter().filter(|f| f.reads_as_written());
        readable
            .filter_map(|function| Self::of(function, tables))
            .collect()
    }

    /// `None` for a function that borrows no such array.
    fn of(function: &'a HirFunction, tables: &ElementTables<'a>) -> Option<Self> {
        let mut arrays = Vec::new();
        for (position, param) in function.params.iter().enumerate() {
            if is_a_borrowed_array(param, tables) {
                let function = function.id;
                arrays.push(BorrowedArray {
                    slot: ArrayParamSlot { function, position },
                    param: param.id,
                });
            }
        }
        if arrays.is_empty() {
            return None;
        }
        Some(Self {
            function,
            values: BodyValues::of(function, tables.results),
            arrays,
        })
    }

    pub(super) fn params(&self) -> impl Iterator<Item = ArrayParamSlot> + '_ {
        self.arrays.iter().map(|array| array.slot)
    }

    /// The arrays of `assumed` this body parks no object of, when the parameters it lends
    /// them on to are lent as `assumed` says.
    pub(super) fn still_lent(
        &self,
        tables: ElementTables<'_>,
        assumed: &LentArrayParams,
    ) -> Vec<ArrayParamSlot> {
        let mut asked = self.arrays.clone();
        asked.retain(|array| assumed.params.contains(&array.slot));
        let names: Vec<ParamId> = asked.iter().map(|array| array.param).collect();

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
        let proof = element.sole_owners_with_params(self.function, &names, OwnArgs::Keep);

        asked.retain(|array| proof.params.contains(&array.param));
        asked.iter().map(|array| array.slot).collect()
    }
}

fn is_a_borrowed_array(param: &HirParameter, tables: &ElementTables<'_>) -> bool {
    !param.ownership.retains_argument() && tables.slots.covers(AskedOf::TeardownArrays, &param.ty)
}
