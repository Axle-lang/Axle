//! What the fixpoint asks of a callee: does it hand its text over, does it only read the text
//! it is lent.
//!
//! Entry: the program, read once. Exit: [`Callees`], the answers of one round, which differ from
//! the previous round's by the functions refuted since.

use std::collections::HashSet;

use axle_hir_core::ids::FunctionId;

use axle_hir::expr::HirCallTarget;
use axle_hir::program::HirProgram;

use axle_sema_facts::ownership::retention::OwnershipFacts;
use axle_sema_facts::ownership::strings::{self, ProvenStrings};

use crate::hir_analyses::memory::launch_result::{CalleeVerdicts, ResultProofs};
use crate::hir_analyses::memory::string_accumulator::{call_only_reads, StringCallees};

/// What the program says of its callees, the same at every round of the fixpoint.
pub(super) struct ProgramCallees {
    /// The shims that return a buffer they allocated.
    native_strings: HashSet<FunctionId>,
    /// The functions with no body here: an accumulator may be lent to one.
    natives: HashSet<FunctionId>,
    /// What a launch's proof reads about a callee besides its `string`.
    verdicts: CalleeVerdicts,
    /// Call resolution.
    facts: OwnershipFacts,
}

impl ProgramCallees {
    pub(super) fn of(program: &HirProgram) -> Self {
        Self {
            native_strings: strings::native_string_fns(program),
            natives: program.function_ids_where(|f| f.is_native).collect(),
            // The strings proven here judge a `string`: no sole-owner verdict is read.
            verdicts: CalleeVerdicts::new(program, HashSet::new()),
            facts: OwnershipFacts::build(program),
        }
    }

    /// The callees of one round, `standing` being the functions no `return` contradicted so far.
    pub(super) fn believing<'a>(&'a self, standing: &'a HashSet<FunctionId>) -> Callees<'a> {
        Callees {
            program: self,
            strings: ProvenStrings {
                native: &self.native_strings,
                owned_returning: standing,
            },
        }
    }
}

/// What one round of the fixpoint knows about callees.
#[derive(Clone, Copy)]
pub(super) struct Callees<'a> {
    program: &'a ProgramCallees,
    /// The native shims and the functions still believed to hand over their text.
    strings: ProvenStrings<'a>,
}

impl<'a> Callees<'a> {
    /// The proofs a launch is judged under in this round.
    pub(super) fn result_proofs(self) -> ResultProofs<'a> {
        let ProgramCallees {
            verdicts, facts, ..
        } = self.program;
        verdicts.proofs(facts, self.strings)
    }
}

impl StringCallees for Callees<'_> {
    fn mints(&self, target: &HirCallTarget) -> bool {
        self.strings.call_returns_owned(target, &self.program.facts)
    }

    fn only_reads(&self, target: &HirCallTarget, index: usize) -> bool {
        call_only_reads(&self.program.facts, &self.program.natives, target, index)
    }
}
