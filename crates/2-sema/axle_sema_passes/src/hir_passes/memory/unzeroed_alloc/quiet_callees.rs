//! The functions a fill loop's store may call without losing the proof: the ones
//! that cannot leave their caller's iteration.
//!
//! Collected from the whole program before the pass starts rewriting it, so the
//! rewrite walk holds no borrow of the function table. A call that raises
//! mid-fill leaves the tail of the buffer as raw bytes a `catch` could read; a
//! call that traps aborts the process and observes nothing.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::FunctionId;

use axle_hir::program::HirProgram;

/// Every function of the program whose call returns normally or aborts: it
/// declares no exception and is not a coroutine
/// ([`HirFunction::may_raise_or_suspend`]).
///
/// A function the program does not carry is absent, so a call to it is refused:
/// the conservative direction, which keeps the zero-fill.
#[derive(Default)]
pub(super) struct QuietCallees {
    functions: HashSet<FunctionId>,
}

impl QuietCallees {
    /// The quiet functions of `program`. An id carried by two entries is quiet
    /// only if both are, so a stale duplicate cannot vouch for a live callee.
    pub(super) fn collect(program: &HirProgram) -> Self {
        let mut every_entry_quiet: HashMap<FunctionId, bool> = HashMap::new();
        for function in &program.functions {
            let quiet = !function.may_raise_or_suspend();
            every_entry_quiet
                .entry(function.id)
                .and_modify(|all_quiet| *all_quiet &= quiet)
                .or_insert(quiet);
        }
        let functions = every_entry_quiet
            .into_iter()
            .filter_map(|(id, all_quiet)| all_quiet.then_some(id))
            .collect();
        Self { functions }
    }

    /// `true` when a call to `callee` cannot leave the caller other than by
    /// returning.
    pub(super) fn holds(&self, callee: FunctionId) -> bool {
        self.functions.contains(&callee)
    }

    /// A quiet set naming exactly `callees`, for tests that build the HIR by
    /// hand.
    #[cfg(test)]
    pub(super) fn of(callees: &[FunctionId]) -> Self {
        Self {
            functions: callees.iter().copied().collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::MachineForm;

    use axle_hir::program::HirFunction;

    use super::*;

    /// A program of three functions: plain, declaring an exception, machine.
    fn program_of_plain_throwing_and_machine() -> (HirProgram, [FunctionId; 3]) {
        let mut program = HirProgram::default();
        let plain = program.push_function(HirFunction::default());
        let throwing = program.push_function(HirFunction {
            throws: vec![HirType::I32],
            ..HirFunction::default()
        });
        let suspending = program.push_function(HirFunction {
            machine: MachineForm::Unlowered,
            ..HirFunction::default()
        });
        (program, [plain, throwing, suspending])
    }

    #[test]
    fn test_collect_plain_function_is_quiet() {
        let (program, [plain, _, _]) = program_of_plain_throwing_and_machine();
        assert!(QuietCallees::collect(&program).holds(plain));
    }

    #[test]
    fn test_collect_throwing_and_machine_functions_are_not_quiet() {
        let (program, [_, throwing, suspending]) = program_of_plain_throwing_and_machine();
        let quiet = QuietCallees::collect(&program);
        assert!(!quiet.holds(throwing));
        assert!(!quiet.holds(suspending));
    }

    /// A stale quiet entry sharing the id of a throwing one cannot vouch for it.
    #[test]
    fn test_collect_an_id_carried_by_a_quiet_and_a_throwing_entry_is_not_quiet() {
        let (mut program, [_, throwing, _]) = program_of_plain_throwing_and_machine();
        program.functions.push(HirFunction {
            id: throwing,
            ..HirFunction::default()
        });
        assert!(!QuietCallees::collect(&program).holds(throwing));
    }

    #[test]
    fn test_collect_function_the_program_does_not_carry_is_not_quiet() {
        let (program, _) = program_of_plain_throwing_and_machine();
        assert!(!QuietCallees::collect(&program).holds(FunctionId::new(99)));
    }
}
