//! The bodies a trait slot can run: per `(trait, class)` the concrete
//! `FunctionId` of each contract method, in contract order.
//!
//! A call through a trait-typed receiver names no body, yet the set it can
//! reach is closed: codegen emits a `switch` over exactly these rows, keyed on
//! the receiver's `__type_id`, whose default arm aborts. Holding the rows turns
//! [`CallEdge::TraitSlot`](crate::call::edge::CallEdge::TraitSlot) from an unknown
//! callee into ordinary edges, one per declarer.
//!
//! Entry: the class and trait tables `hir_builder` produced. Exit: a pure
//! value. Two derivations over one program agree, which is what lets a pass
//! scheduled before the analysis that publishes
//! `HirProgram::trait_dispatch_rows` read the same answer codegen will follow.
//!
//! Which way it errs: a class whose row is incomplete is left out (conformance
//! already refused it), and [`TraitRows::bodies`] answers `None` for a slot no
//! row carries, so a consumer falls back to its own unknown-callee direction
//! and never reads an empty expansion as "reaches nothing".

use std::collections::HashMap;

use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::positions::TraitMethodIndex;

use axle_hir::program::{HirProgram, HirTypeDef};

/// The dispatch table as a value, keyed by `(trait, implementing class)`.
///
/// A class still waiting for its type arguments ([`HirProgram::is_open_generic`])
/// has no emitted body, so it gets no row: a row naming one would send a dispatch
/// arm to a function nobody defines.
pub fn build_table(program: &HirProgram) -> HashMap<(TypeId, TypeId), Vec<FunctionId>> {
    let concrete_classes = program.types.iter().filter_map(|(id, def)| {
        let is_class = matches!(def, HirTypeDef::Class { .. });
        (is_class && !program.is_open_generic(*id)).then_some(*id)
    });

    let mut table = HashMap::new();
    for class_id in concrete_classes {
        for iface in program.declared_trait_closure(class_id) {
            if let Some(row) = build_row(program, class_id, iface) {
                table.insert((iface, class_id), row);
            }
        }
    }
    table
}

/// The same table re-keyed by **trait**: for one trait, every row (one per
/// implementing class).
///
/// Re-keyed once, here: two copies could disagree about which rows a trait
/// call reaches while codegen's `switch` follows only one of them.
fn build_by_trait(program: &HirProgram) -> HashMap<TypeId, Vec<Vec<FunctionId>>> {
    let mut by_trait: HashMap<TypeId, Vec<Vec<FunctionId>>> = HashMap::new();
    for ((trait_id, _class), row) in build_table(program) {
        by_trait.entry(trait_id).or_default().push(row);
    }
    by_trait
}

/// The dispatch row for `(iface, class_id)`, or `None` when `iface` is not a
/// trait or a contract method has no body on the class.
///
/// A class-provided body (own or inherited) wins; otherwise a trait default
/// grafted onto the class satisfies the slot. Both lookups are the queries
/// static dispatch and conformance use, so the row cannot resolve a slot the
/// other paths would reject.
fn build_row(program: &HirProgram, class_id: TypeId, iface: TypeId) -> Option<Vec<FunctionId>> {
    let HirTypeDef::Trait { methods, .. } = program.type_def(iface) else {
        return None;
    };
    let row: Vec<FunctionId> = methods
        .iter()
        .filter_map(|m| program.trait_slot_body(class_id, iface, &m.name))
        .collect();
    (row.len() == methods.len()).then_some(row)
}

/// Every row a trait call can reach, gathered by trait: the implementing
/// classes plus the coercion boxes lowered for header-less declarers.
///
/// The box rows come from [`HirProgram::trait_box_rows`] because their class
/// rows only reach the class tables in a later analysis; a reader scheduled
/// before it would otherwise miss the body a boxed primitive runs.
#[derive(Debug, Default)]
pub struct TraitRows {
    by_trait: HashMap<TypeId, Vec<Vec<FunctionId>>>,
}

impl TraitRows {
    /// The rows of `program`.
    pub fn of(program: &HirProgram) -> Self {
        let mut by_trait = build_by_trait(program);
        for boxed in &program.trait_box_rows {
            by_trait
                .entry(boxed.trait_id)
                .or_default()
                .push(boxed.shims.clone());
        }
        Self { by_trait }
    }

    /// Rows built by hand, for a test whose premise is the table itself.
    #[cfg(test)]
    pub fn from_table(by_trait: HashMap<TypeId, Vec<Vec<FunctionId>>>) -> Self {
        Self { by_trait }
    }

    /// Every row `trait_id` can reach, or `None` when the trait has none.
    pub fn rows_of(&self, trait_id: TypeId) -> Option<&[Vec<FunctionId>]> {
        self.by_trait.get(&trait_id).map(Vec::as_slice)
    }

    /// Every trait that has at least one row.
    pub fn traits(&self) -> impl Iterator<Item = TypeId> + '_ {
        self.by_trait.keys().copied()
    }

    /// The bodies slot `method_index` of `trait_id` can run, one per row.
    ///
    /// `None` when the trait has no row or a row lacks the slot: the set is
    /// then not known to be whole, and a partial set read as the whole would
    /// be a proof over bodies nobody looked at.
    pub fn bodies(
        &self,
        trait_id: TypeId,
        method_index: TraitMethodIndex,
    ) -> Option<Vec<FunctionId>> {
        let rows = self
            .by_trait
            .get(&trait_id)
            .filter(|rows| !rows.is_empty())?;
        rows.iter()
            .map(|row| row.get(method_index.index()).copied())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TRAIT: TypeId = TypeId::new(3);
    const FIRST_BODY: FunctionId = FunctionId::new(10);
    const SECOND_BODY: FunctionId = FunctionId::new(11);
    const OTHER_SLOT_BODY: FunctionId = FunctionId::new(12);

    fn rows(rows: Vec<Vec<FunctionId>>) -> TraitRows {
        TraitRows {
            by_trait: HashMap::from([(TRAIT, rows)]),
        }
    }

    #[test]
    fn test_bodies_lists_one_body_per_declarer() {
        let table = rows(vec![vec![FIRST_BODY, OTHER_SLOT_BODY], vec![SECOND_BODY]]);
        assert_eq!(
            table.bodies(TRAIT, TraitMethodIndex::new(0)),
            Some(vec![FIRST_BODY, SECOND_BODY])
        );
    }

    #[test]
    fn test_bodies_refuses_a_slot_one_row_lacks() {
        let table = rows(vec![vec![FIRST_BODY, OTHER_SLOT_BODY], vec![SECOND_BODY]]);
        assert_eq!(table.bodies(TRAIT, TraitMethodIndex::new(1)), None);
    }

    #[test]
    fn test_bodies_refuses_a_trait_nobody_declares() {
        assert_eq!(
            TraitRows::default().bodies(TRAIT, TraitMethodIndex::new(0)),
            None
        );
        assert_eq!(
            rows(Vec::new()).bodies(TRAIT, TraitMethodIndex::new(0)),
            None
        );
    }
}
