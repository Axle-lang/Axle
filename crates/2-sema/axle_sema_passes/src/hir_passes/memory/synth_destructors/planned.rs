//! Everything one run adds to the program: decided first, written after.
//!
//! ```text
//!  &program ─► PlannedTeardowns::of ─┬─ tails             after each drop() the user wrote
//!                                    ├─ destructors       for the types that wrote none
//!                                    └─ by_runtime_class  for the bases that must ask the object
//!                                              │
//!  &mut program ◄── write_into ◄───────────────┘
//! ```
//!
//! The two halves never mix: a destructor pushed while another is being decided would be read
//! as one the user wrote.
//!
//! Entry: the payload decision is stamped (`HirProgram::set_field_payloads`). Exit: every type
//! of the [`TeardownSet`] has its destructor on the program.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::TypeId;

use axle_hir::program::HirProgram;

use axle_sema_facts::ownership::retention::OwnershipFacts;

use super::class_crates::ClassCrates;
use super::explicit_tail::ExplicitTail;
use super::plan::{DtorFacts, DtorPlan};
use super::runtime_class::TeardownByRuntimeClass;
use super::teardown_set::TeardownSet;

/// The functions a run adds, and the tails it appends.
pub(super) struct PlannedTeardowns {
    tails: Vec<ExplicitTail>,
    destructors: Vec<DtorPlan>,
    by_runtime_class: Vec<TeardownByRuntimeClass>,
}

impl PlannedTeardowns {
    /// Decide what `program` is owed. Nothing is written.
    pub(super) fn of(
        program: &HirProgram,
        teardowns: &TeardownSet,
        ownership: &OwnershipFacts,
    ) -> Self {
        let crates = ClassCrates::of(program);
        let facts = DtorFacts {
            teardowns,
            fields: teardowns.fields_of(program),
            crates: &crates,
        };
        Self {
            tails: ExplicitTail::of_program(facts.fields, teardowns, ownership),
            destructors: facts.plans(),
            by_runtime_class: TeardownByRuntimeClass::of_program(program, teardowns, &crates),
        }
    }

    /// The types this run writes a destructor for, as opposed to the ones that declare theirs.
    pub(super) fn synthesised(&self) -> HashSet<TypeId> {
        self.destructors.iter().map(|plan| plan.class_id).collect()
    }

    /// Write everything into `program`.
    pub(super) fn write_into(self, program: &mut HirProgram) {
        let mut ids = program.take_node_id_allocator();
        for tail in self.tails {
            tail.append(program, &mut ids);
        }
        for plan in self.destructors {
            program.push_function(plan.into_function(&mut ids));
        }
        let mut function_of = HashMap::with_capacity(self.by_runtime_class.len());
        for teardown in self.by_runtime_class {
            let class = teardown.class;
            let function = program.push_function(teardown.into_function(&mut ids));
            function_of.insert(class, function);
        }
        program.set_class_teardown_fns(function_of);
        program.restore_node_id_allocator(ids);
    }
}
