//! [`FieldWriters`] closed over the call graph: whether running a function can
//! rebind a field, or release the object a view was read from.
//!
//! A function does what it writes itself, and what every function it runs does. The
//! functions that may do **anything** are the same whatever the question, so they are
//! closed over their callers once; a question about one field then walks only up from
//! the stores of that field, and stops wherever it meets them.
//!
//! Entry: the writers, filled by the walk of every body, and the program they were
//! read from. Exit: one answer per function and question. A function the program does
//! not hold is a doubt, and a doubt answers yes.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::FunctionId;
use axle_hir_core::verdict::{FieldSlot, Wait};

use axle_hir::program::HirProgram;

use axle_sema_kernel::dataflow::{propagate, propagate_bounded};

use super::field_writers::{Doers, FieldWriters};

/// What running each function of a program may do to the objects others hold.
pub(in crate::hir_passes::memory) struct CallerReach<'a> {
    writers: &'a FieldWriters,
    /// The functions that may do anything, by position, with every function that runs
    /// one.
    doing_anything: Vec<bool>,
    /// The functions that may release an object, beside those.
    releasing: HashSet<FunctionId>,
    /// The functions that may rebind each field asked about, beside those.
    rebinding: HashMap<FieldSlot, HashSet<FunctionId>>,
}

impl<'a> CallerReach<'a> {
    pub(in crate::hir_passes::memory) fn of(
        writers: &'a FieldWriters,
        program: &HirProgram,
    ) -> Self {
        let mut reach = Self {
            writers,
            doing_anything: propagate_bounded(
                program.functions.len(),
                writers.doing_anything_themselves(program),
                |function| writers.runners_of(function).collect::<Vec<FunctionId>>(),
            ),
            releasing: HashSet::new(),
            rebinding: HashMap::new(),
        };
        reach.releasing = reach.running(&writers.releasers);
        reach
    }

    /// Whether running `function` may store into the field `key`.
    pub(in crate::hir_passes::memory) fn may_rebind(
        &mut self,
        function: FunctionId,
        key: FieldSlot,
    ) -> bool {
        if self.may_do_anything(function) {
            return true;
        }
        if !self.rebinding.contains_key(&key) {
            let rebinding = match self.writers.stores.get(&key) {
                Some(storing) => self.running(storing),
                None => HashSet::new(),
            };
            self.rebinding.insert(key, rebinding);
        }
        self.rebinding[&key].contains(&function)
    }

    /// Whether running `function` may release an object it did not allocate.
    pub(in crate::hir_passes::memory) fn may_release_a_holder(&self, function: FunctionId) -> bool {
        self.may_do_anything(function) || self.releasing.contains(&function)
    }

    fn may_do_anything(&self, function: FunctionId) -> bool {
        self.knows_anything_of(function).unwrap_or(true)
    }

    /// `None` for a function the program does not hold.
    fn knows_anything_of(&self, function: FunctionId) -> Option<bool> {
        self.doing_anything.get(function.index()).copied()
    }

    /// `doers` and every function that runs one, short of the functions that may do
    /// anything: whoever runs one of those is already among them.
    fn running(&self, doers: &Doers) -> HashSet<FunctionId> {
        let undecided = |function: &FunctionId| self.knows_anything_of(*function) == Some(false);
        let ids = |functions: &HashSet<FunctionId>| -> Vec<FunctionId> {
            functions.iter().copied().filter(undecided).collect()
        };
        let mut running = propagate(ids(&doers.anywhere), |function| {
            let runners = self.writers.runners_of(function);
            runners.filter(undecided).collect::<Vec<FunctionId>>()
        });
        running.extend(propagate(ids(&doers.own_object), |function| {
            let callers = self.writers.callers_of(function);
            callers.filter(undecided).collect::<Vec<FunctionId>>()
        }));
        running
    }
}

impl FieldWriters {
    /// The functions that call the body of `function` on an object of their own.
    fn callers_of(&self, function: FunctionId) -> impl Iterator<Item = FunctionId> + '_ {
        self.callers_of
            .get(&function)
            .into_iter()
            .flatten()
            .copied()
    }

    /// The functions that run the body of `function`, on an object of theirs or on one
    /// they build.
    fn runners_of(&self, function: FunctionId) -> impl Iterator<Item = FunctionId> + '_ {
        let builders = self.constructed_by.get(&function);
        self.callers_of(function)
            .chain(builders.into_iter().flatten().copied())
    }

    /// The functions that run code no body here shows.
    fn doing_anything_themselves(&self, program: &HirProgram) -> Vec<FunctionId> {
        let running_unseen_code = self
            .callers_of
            .iter()
            .chain(&self.constructed_by)
            .filter(|(callee, _)| runs_unseen_code(program, **callee))
            .flat_map(|(_, runners)| runners);
        self.unbounded
            .iter()
            .chain(running_unseen_code)
            .copied()
            .collect()
    }
}

/// Whether `callee` may run a body this build does not hold.
///
/// A native shim that returns cannot reach an Axle field. One that parks the task
/// lets another task store into it meanwhile.
fn runs_unseen_code(program: &HirProgram, callee: FunctionId) -> bool {
    program
        .try_function(callee)
        .is_none_or(|f| match (f.holds_a_body(), f.is_native, f.wait) {
            (true, _, _) => false,
            (false, false, _) => true,
            (false, true, Wait::Parks) => true,
            (false, true, Wait::Returns) => false,
        })
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use axle_hir_core::ids::TypeId;
    use axle_hir_core::positions::FieldIndex;

    use axle_hir::program::HirFunction;

    use super::*;

    const KEY: FieldSlot = FieldSlot {
        origin: TypeId::new(1),
        index: FieldIndex::new(0),
    };
    const OTHER_KEY: FieldSlot = FieldSlot {
        origin: TypeId::new(1),
        index: FieldIndex::new(1),
    };

    /// A program of `count` functions, each with a body.
    fn program_of(count: usize) -> HirProgram {
        let mut program = HirProgram::new();
        for _ in 0..count {
            program.push_function(Default::default());
        }
        program
    }

    /// Which functions of `program` may rebind `key`, by position.
    fn rebinding(writers: &FieldWriters, program: &HirProgram, key: FieldSlot) -> Vec<bool> {
        let mut reach = CallerReach::of(writers, program);
        program
            .functions
            .iter()
            .map(|f| reach.may_rebind(f.id, key))
            .collect()
    }

    #[test]
    fn test_caller_reach_store_reaches_its_callers_and_no_one_else() {
        let program = program_of(3);
        let mut writers = FieldWriters::default();
        writers.stores.entry(KEY).or_default().anywhere = HashSet::from([FunctionId::new(2)]);
        writers.add_edge(FunctionId::new(1), FunctionId::new(2));
        assert_eq!(
            rebinding(&writers, &program, KEY),
            vec![false, true, true],
            "the storing function and its caller may rebind the field; a bystander may not"
        );
        assert_eq!(
            rebinding(&writers, &program, OTHER_KEY),
            vec![false, false, false],
            "a store of one field says nothing about another"
        );
    }

    /// A native shim that parks the task lets another task store into any field
    /// while the caller waits, so the caller may rebind it; the same shim that
    /// returns reaches no Axle field. Reddens when the `Wait::Parks` arm of
    /// `runs_unseen_code` is removed: the first assertion then reads `[false, false]`.
    #[test]
    fn test_caller_reach_parking_native_callee_rebinds_every_field() {
        let native = |wait| HirFunction {
            id: FunctionId::new(1),
            is_native: true,
            wait,
            ..Default::default()
        };
        for (wait, expected) in [(Wait::Parks, true), (Wait::Returns, false)] {
            let mut program = program_of(1);
            program.push_function(native(wait));
            let mut writers = FieldWriters::default();
            writers.add_edge(FunctionId::new(0), FunctionId::new(1));
            assert_eq!(
                rebinding(&writers, &program, KEY),
                vec![expected, false],
                "a caller of a native shim that {wait:?} may rebind a field only when it parks"
            );
        }
    }

    #[test]
    fn test_caller_reach_unbounded_function_rebinds_every_field() {
        let program = program_of(2);
        let mut writers = FieldWriters::default();
        writers.unbounded.insert(FunctionId::new(1));
        assert_eq!(rebinding(&writers, &program, OTHER_KEY), vec![false, true]);
    }

    #[test]
    fn test_caller_reach_call_to_a_function_with_no_body_makes_the_caller_unbounded() {
        let program = program_of(1);
        let mut writers = FieldWriters::default();
        writers.add_edge(FunctionId::new(0), FunctionId::new(9));
        assert_eq!(
            rebinding(&writers, &program, KEY),
            vec![true],
            "a callee the program holds no function for may run anything"
        );
    }

    #[test]
    fn test_caller_reach_edge_to_a_pure_body_leaves_the_caller_clear() {
        let program = program_of(2);
        let mut writers = FieldWriters::default();
        writers.add_edge(FunctionId::new(0), FunctionId::new(1));
        assert_eq!(rebinding(&writers, &program, KEY), vec![false, false]);
    }

    /// `0` builds an object with constructor `2`, `1` runs the same body on its own
    /// object: only `1` feels what the body does to the object it is given.
    #[test]
    fn test_caller_reach_a_constructor_store_is_felt_by_its_callers_not_its_builders() {
        let program = program_of(3);
        let constructor = FunctionId::new(2);
        let mut writers = FieldWriters::default();
        writers.stores.entry(KEY).or_default().own_object = HashSet::from([constructor]);
        writers.releasers.own_object = HashSet::from([constructor]);
        writers.add_edge(FunctionId::new(1), constructor);
        writers
            .constructed_by
            .insert(constructor, HashSet::from([FunctionId::new(0)]));

        assert_eq!(rebinding(&writers, &program, KEY), [false, true, true]);
        let reach = CallerReach::of(&writers, &program);
        let releasing: Vec<bool> = program
            .functions
            .iter()
            .map(|f| reach.may_release_a_holder(f.id))
            .collect();
        assert_eq!(releasing, [false, true, true]);
    }

    /// `3` calls `2`, which calls both the storing `0` and the unbounded `1`: the walk
    /// from the store stops at `2`, already known, and still answers for `3`.
    #[test]
    fn test_caller_reach_answers_past_the_function_the_walk_stops_at() {
        let program = program_of(5);
        let [storing, unbounded, both, above] = [0, 1, 2, 3].map(FunctionId::new);
        let mut writers = FieldWriters::default();
        writers.stores.entry(KEY).or_default().anywhere = HashSet::from([storing]);
        writers.unbounded.insert(unbounded);
        writers.add_edge(both, storing);
        writers.add_edge(both, unbounded);
        writers.add_edge(above, both);
        assert_eq!(
            rebinding(&writers, &program, KEY),
            [true, true, true, true, false]
        );
        assert_eq!(
            rebinding(&writers, &program, OTHER_KEY),
            [false, true, true, true, false]
        );
    }

    #[test]
    fn test_caller_reach_function_outside_the_program_is_a_doubt() {
        let program = program_of(1);
        let writers = FieldWriters::default();
        let mut reach = CallerReach::of(&writers, &program);
        let outside = FunctionId::new(9);
        assert!(reach.may_rebind(outside, KEY));
        assert!(reach.may_release_a_holder(outside));
    }
}
