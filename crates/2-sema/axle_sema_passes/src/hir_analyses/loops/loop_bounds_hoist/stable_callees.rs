//! The callees a hoisted loop may call without losing its precheck.
//!
//! A precheck speaks for the array's length and for every value it reads at the
//! preheader, for the whole nest. A call keeps that true when its callee can
//! neither move an array nor change a value the precheck read — and, because
//! the precheck traps before iterations the loop might not reach, when the call
//! also returns normally. This is a different claim from the LLVM `memory(...)`
//! summary [`axle_hir_core::verdict::PurityInfo`] holds, and weaker in one respect:
//! an abort that never returns is irrelevant to an array's length (it is the
//! fatal trap the precheck already stands in for), whereas the summary must not
//! call a body that may abort read-only.
//!
//! # What a stable callee is
//!
//! A function whose write summary ([`axle_hir::program::HirFunction::writes_when_called`],
//! stamped by `callee_writes_final`) is not `Anything` — it stores nothing, or
//! only scalars into field slots and array elements, and frees, reallocates and
//! re-points nothing, transitively over everything it calls — and which either
//!
//!   * is proven by [`axle_hir_core::verdict::PurityInfo`] to write nothing and free
//!     nothing: that stamp holds for a native with a pin, which has no
//!     termination entry; or
//!   * returns normally or traps (`termination.will_return`, never held by a
//!     callee that recurses or loops) and lets no exception out (`may_throw()` is false;
//!     an exception leaves the loop early, so the accesses after the call would
//!     not run and the precheck would trap for an iteration the program never
//!     reached).
//!
//! The control facts are asked of the callee itself: `will_return` is already
//! closed over its callees, and a callee that catches what its own callee raises
//! lets nothing out.
//!
//! # What the verdict carries
//!
//! The field slots the callee stores, transitively. They are writes of the
//! calling region: a bound or an index that reads one of them is no longer
//! invariant, and the scan files them with the region's own stores.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::FunctionId;
use axle_hir_core::verdict::FieldSlot;

use axle_hir::program::{HirFunction, HirProgram};

/// The functions a call may reach without invalidating a hoisted precheck, each
/// with the field slots its execution stores.
#[derive(Default)]
pub(super) struct StableCallees {
    slots: HashMap<FunctionId, HashSet<FieldSlot>>,
}

impl StableCallees {
    /// The slots `callee` stores, or `None` when it is not known stable.
    pub(super) fn stored_slots(&self, callee: FunctionId) -> Option<&HashSet<FieldSlot>> {
        self.slots.get(&callee)
    }

    /// A table in which each of `callees` stores nothing.
    #[cfg(test)]
    pub(super) fn storing_nothing(callees: impl IntoIterator<Item = FunctionId>) -> Self {
        Self {
            slots: callees.into_iter().map(|id| (id, HashSet::new())).collect(),
        }
    }

    /// A table naming the slots each callee stores.
    #[cfg(test)]
    pub(super) fn storing(callees: impl IntoIterator<Item = (FunctionId, Vec<FieldSlot>)>) -> Self {
        Self {
            slots: callees
                .into_iter()
                .map(|(id, slots)| (id, slots.into_iter().collect()))
                .collect(),
        }
    }

    /// The stable callees of `program`, read off each function's write summary.
    pub(super) fn of(program: &HirProgram) -> Self {
        let proven = purity_proven(program);
        let slots = program
            .functions
            .iter()
            .filter(|f| proven.contains(&f.id) || returns_without_unwinding(program, f))
            .filter_map(|f| {
                let stored = f.writes_when_called.stored_slots()?;
                Some((f.id, stored.iter().copied().collect()))
            })
            .collect();
        Self { slots }
    }
}

/// Whether control always comes back from `function`, with no exception on the
/// way.
fn returns_without_unwinding(program: &HirProgram, function: &HirFunction) -> bool {
    !function.may_throw()
        && program
            .termination
            .get(&function.id)
            .is_some_and(|info| info.will_return)
}

/// The callees whose purity stamp already says they write nothing and free
/// nothing: a call to one has no path to move an array or change a value. If
/// the optional `nofree` pass did not run, fewer callees pass, never a wrong
/// one.
fn purity_proven(program: &HirProgram) -> HashSet<FunctionId> {
    program
        .purity
        .iter()
        .filter(|(_, info)| info.no_free && info.memory_effect.writes_nothing())
        .map(|(id, _)| *id)
        .collect()
}

#[cfg(test)]
mod tests {
    use axle_hir_core::ids::TypeId;
    use axle_hir_core::positions::FieldIndex;
    use axle_hir_core::verdict::{
        CalleeWrites, ErrorMask, MemoryEffect, PurityInfo, TerminationInfo,
    };

    use super::*;

    fn slot(index: u32) -> FieldSlot {
        FieldSlot {
            origin: TypeId::new(3),
            index: FieldIndex::new(index),
        }
    }

    /// A function summarised `writes`, stamped as returning and not throwing.
    fn function(id: u32, writes: CalleeWrites) -> HirFunction {
        let mut function = HirFunction {
            id: FunctionId::new(id),
            ..Default::default()
        };
        function.set_writes_when_called(writes);
        function
    }

    fn program_of(functions: Vec<HirFunction>) -> HirProgram {
        let mut program = HirProgram::default();
        for f in &functions {
            program.termination.insert(
                f.id,
                TerminationInfo {
                    will_return: true,
                    must_progress: true,
                },
            );
        }
        program.functions = functions;
        program
    }

    #[test]
    fn test_of_a_scalar_store_summary_is_stable_and_reports_its_slots() {
        let program = program_of(vec![function(
            0,
            CalleeWrites::scalar_field(slot(2)).join(&CalleeWrites::scalar_field(slot(5))),
        )]);
        assert_eq!(
            StableCallees::of(&program).stored_slots(FunctionId::new(0)),
            Some(&HashSet::from([slot(2), slot(5)]))
        );
    }

    #[test]
    fn test_of_a_function_that_writes_nothing_is_stable_with_no_slot() {
        let program = program_of(vec![function(0, CalleeWrites::Nothing)]);
        assert_eq!(
            StableCallees::of(&program).stored_slots(FunctionId::new(0)),
            Some(&HashSet::new())
        );
    }

    #[test]
    fn test_of_a_function_that_may_write_anything_is_refused() {
        let program = program_of(vec![function(0, CalleeWrites::Anything)]);
        assert_eq!(
            StableCallees::of(&program).stored_slots(FunctionId::new(0)),
            None
        );
    }

    /// A summary no row stamped reads `Anything`, so a program the summary
    /// pass never ran hoists nothing across a call.
    #[test]
    fn test_of_an_unsummarised_function_is_refused() {
        let program = program_of(vec![HirFunction {
            id: FunctionId::new(0),
            ..Default::default()
        }]);
        assert_eq!(
            StableCallees::of(&program).stored_slots(FunctionId::new(0)),
            None
        );
    }

    /// A callee that may throw or may not return is refused whatever it
    /// writes: the precheck traps before iterations the program might not
    /// reach.
    #[test]
    fn test_of_a_callee_that_may_not_return_or_unwinds_is_refused() {
        let mut never_returns = program_of(vec![function(0, CalleeWrites::Nothing)]);
        never_returns.termination.clear();
        assert_eq!(
            StableCallees::of(&never_returns).stored_slots(FunctionId::new(0)),
            None,
            "no termination proof"
        );

        let mut throws = function(0, CalleeWrites::Nothing);
        throws.set_escapes(ErrorMask::unnamed());
        assert_eq!(
            StableCallees::of(&program_of(vec![throws])).stored_slots(FunctionId::new(0)),
            None
        );
    }

    #[test]
    fn test_of_a_callee_whose_termination_is_unproven_is_refused_even_when_it_writes_nothing() {
        let mut program = program_of(vec![function(0, CalleeWrites::Nothing)]);
        program.termination.insert(
            FunctionId::new(0),
            TerminationInfo {
                will_return: false,
                must_progress: true,
            },
        );
        assert_eq!(
            StableCallees::of(&program).stored_slots(FunctionId::new(0)),
            None
        );
    }

    /// A pinned native holds no termination entry, so the purity stamp stands
    /// for the control half; a read-only stamp is not evidence it cannot free.
    #[test]
    fn test_of_a_purity_proven_native_is_stable_and_a_read_only_one_is_not() {
        let native = |id: u32, writes: CalleeWrites| {
            let mut f = function(id, writes);
            f.is_native = true;
            f
        };
        let mut program = HirProgram::default();
        program.functions = vec![
            native(0, CalleeWrites::Nothing),
            native(1, CalleeWrites::Nothing),
        ];
        program.purity.insert(
            FunctionId::new(0),
            PurityInfo {
                memory_effect: MemoryEffect::None,
                no_free: true,
                no_sync: true,
            },
        );
        program.purity.insert(
            FunctionId::new(1),
            PurityInfo {
                memory_effect: MemoryEffect::ReadOnly,
                no_free: false,
                no_sync: false,
            },
        );
        let stable = StableCallees::of(&program);
        assert_eq!(
            stable.stored_slots(FunctionId::new(0)),
            Some(&HashSet::new())
        );
        assert_eq!(stable.stored_slots(FunctionId::new(1)), None);
    }
}
