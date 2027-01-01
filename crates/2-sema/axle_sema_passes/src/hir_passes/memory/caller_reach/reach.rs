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

use axle_hir::expr::HirExpr;
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::stmt::HirStmt;
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};

use axle_sema_facts::ownership::retention::OwnershipFacts;
use axle_sema_kernel::dataflow::{propagate, propagate_bounded};

use super::field_writers::{ActingFunctions, BodyRun, FieldPart, FieldWriters, Freed};

/// What running each function of a program may do to the objects others hold.
pub(in crate::hir_passes::memory) struct CallerReach<'a> {
    writers: &'a FieldWriters,
    /// The functions that may do anything, by position, with every function that runs
    /// one.
    doing_anything: Vec<bool>,
    /// The functions that may release an object, beside those.
    releasing: Releasing,
    /// The functions that may free any storage, beside those.
    freeing_storage: Releasing,
    /// The functions that may store into each part asked about, beside those.
    rebinding: HashMap<FieldPart, HashSet<FunctionId>>,
}

/// The functions that may release what they did not allocate, by whose it is.
#[derive(Default)]
struct Releasing {
    /// Anybody's: whoever runs them feels it.
    of_anyone: HashSet<FunctionId>,
    /// What the object they are given held: whoever builds a new one feels nothing.
    of_their_object: HashSet<FunctionId>,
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
            releasing: Releasing::default(),
            freeing_storage: Releasing::default(),
            rebinding: HashMap::new(),
        };
        reach.releasing = reach.reached_from(&writers.releasers);
        reach.freeing_storage = reach.reached_from(&writers.storage_releasers);
        reach
    }

    /// `releasers`, with every function that runs one.
    fn reached_from(&self, releasers: &ActingFunctions) -> Releasing {
        Releasing {
            of_anyone: self.runners(&releasers.anywhere),
            of_their_object: self.callers(&releasers.own_object),
        }
    }

    fn releasing(&self, freed: Freed) -> &Releasing {
        match freed {
            Freed::Object => &self.releasing,
            Freed::Storage => &self.freeing_storage,
        }
    }

    /// Whether running `function` may store into `part`.
    pub(in crate::hir_passes::memory) fn may_rebind(
        &mut self,
        function: FunctionId,
        part: FieldPart,
    ) -> bool {
        if self.may_do_anything(function) {
            return true;
        }
        if !self.rebinding.contains_key(&part) {
            let rebinding = match self.writers.stores.get(&part) {
                Some(storing) => {
                    let mut rebinding = self.runners(&storing.anywhere);
                    rebinding.extend(self.callers(&storing.own_object));
                    rebinding
                }
                None => HashSet::new(),
            };
            self.rebinding.insert(part, rebinding);
        }
        self.rebinding[&part].contains(&function)
    }

    /// Whether running `function` may release an object it did not allocate.
    pub(in crate::hir_passes::memory) fn may_release_a_holder(&self, function: FunctionId) -> bool {
        self.running_may_free(function, Freed::Object)
    }

    fn running_may_free(&self, function: FunctionId, freed: Freed) -> bool {
        let of_their_object = &self.releasing(freed).of_their_object;
        self.building_may_free(function, freed) || of_their_object.contains(&function)
    }

    /// Whether running the constructor `function` on a new object may free what it did not
    /// allocate.
    fn building_may_free(&self, function: FunctionId, freed: Freed) -> bool {
        self.may_do_anything(function) || self.releasing(freed).of_anyone.contains(&function)
    }

    /// Whether running `constructor` on the object being built may release an object a
    /// place of its caller holds. One the site does not name may do anything.
    pub(in crate::hir_passes::memory) fn construction_releases_a_holder(
        &self,
        constructor: Option<FunctionId>,
    ) -> bool {
        constructor.is_none_or(|constructor| self.building_may_free(constructor, Freed::Object))
    }

    /// Whether `call`, a call or a `new`, may release an object a place of its caller
    /// holds, once its arguments are evaluated.
    pub(in crate::hir_passes::memory) fn call_releases_a_holder(
        &self,
        call: &HirExpr,
        facts: &OwnershipFacts,
    ) -> bool {
        self.call_may_free(call, Freed::Object, facts)
    }

    fn call_may_free(&self, call: &HirExpr, freed: Freed, facts: &OwnershipFacts) -> bool {
        match self.writers.body_run_by(call, facts) {
            BodyRun::Nothing => false,
            BodyRun::Called(callee) => self.running_may_free(callee, freed),
            BodyRun::OneOf(callees) => {
                let mut callees = callees.into_iter();
                callees.any(|callee| self.running_may_free(callee, freed))
            }
            BodyRun::Building(constructor) => self.building_may_free(constructor, freed),
            BodyRun::Unnamed => true,
        }
    }

    /// Whether evaluating `expr` itself, its operands aside, may release an object some
    /// place holds.
    pub(super) fn node_releases_a_holder(&self, expr: &HirExpr, facts: &OwnershipFacts) -> bool {
        self.node_may_free(expr, Freed::Object, facts)
    }

    fn node_may_free(&self, expr: &HirExpr, freed: Freed, facts: &OwnershipFacts) -> bool {
        let frees_itself = match freed {
            Freed::Object => FieldWriters::releases_a_holder_itself(expr, facts),
            Freed::Storage => FieldWriters::frees_storage_itself(expr, facts),
        };
        frees_itself || self.call_may_free(expr, freed, facts)
    }

    /// Whether evaluating `expr` itself, its operands aside, may store into the field
    /// `key`. Building an object counts as calling its constructor, which a store into
    /// the new object alone makes a needless leak.
    pub(super) fn node_rebinds(
        &mut self,
        expr: &HirExpr,
        part: FieldPart,
        facts: &OwnershipFacts,
    ) -> bool {
        if FieldPart::stored_by(expr).is_some_and(|(stored, _)| stored == part) {
            return true;
        }
        match self.writers.body_run_by(expr, facts) {
            BodyRun::Nothing => false,
            BodyRun::Called(body) | BodyRun::Building(body) => self.may_rebind(body, part),
            BodyRun::OneOf(bodies) => bodies.into_iter().any(|body| self.may_rebind(body, part)),
            BodyRun::Unnamed => true,
        }
    }

    /// Whether evaluating the whole of `expr` may take `freed` away from some place.
    pub(in crate::hir_passes::memory) fn evaluation_may_free(
        &self,
        expr: &HirExpr,
        freed: Freed,
        facts: &OwnershipFacts,
    ) -> bool {
        let mut evaluation = Evaluation {
            reach: self,
            freed,
            facts,
            releases: false,
        };
        evaluation.visit_expr(expr);
        evaluation.releases
    }

    /// Whether running `function` may run code nobody can name here.
    pub(super) fn may_do_anything(&self, function: FunctionId) -> bool {
        self.knows_anything_of(function).unwrap_or(true)
    }

    /// `None` for a function the program does not hold.
    fn knows_anything_of(&self, function: FunctionId) -> Option<bool> {
        self.doing_anything.get(function.index()).copied()
    }

    /// `doing` and every function that runs one, short of the functions that may do
    /// anything: whoever runs one of those is already among them.
    fn runners(&self, doing: &HashSet<FunctionId>) -> HashSet<FunctionId> {
        self.closed_over(doing, |function| {
            self.writers
                .runners_of(function)
                .collect::<Vec<FunctionId>>()
        })
    }

    /// `doing` and every function that calls one on an object of its own.
    fn callers(&self, doing: &HashSet<FunctionId>) -> HashSet<FunctionId> {
        self.closed_over(doing, |function| {
            self.writers
                .callers_of(function)
                .collect::<Vec<FunctionId>>()
        })
    }

    fn closed_over(
        &self,
        doing: &HashSet<FunctionId>,
        above: impl Fn(FunctionId) -> Vec<FunctionId>,
    ) -> HashSet<FunctionId> {
        let is_left_to_decide =
            |function: &FunctionId| self.knows_anything_of(*function) == Some(false);
        let themselves: Vec<FunctionId> = doing.iter().copied().filter(is_left_to_decide).collect();
        propagate(themselves, |function| {
            let above = above(function).into_iter();
            above.filter(is_left_to_decide).collect::<Vec<FunctionId>>()
        })
    }
}

/// The walk of one expression, stopped at the first node that may release.
struct Evaluation<'a> {
    reach: &'a CallerReach<'a>,
    freed: Freed,
    facts: &'a OwnershipFacts,
    releases: bool,
}

impl HirVisit for Evaluation<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        self.releases |= stmt.kind.releases_what_a_place_holds();
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if self.releases {
            return;
        }
        self.releases = expr.kind.hands_off_to_another_task()
            || self.reach.node_may_free(expr, self.freed, self.facts);
        walk_hir_expr(self, expr);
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
            .filter(|(callee, _)| {
                program
                    .try_function(**callee)
                    .is_none_or(HirFunction::may_run_an_unseen_body)
            })
            .flat_map(|(_, runners)| runners);
        let unseen_themselves = program
            .functions
            .iter()
            .filter(|function| function.may_run_an_unseen_body())
            .map(|function| &function.id);
        self.unbounded
            .iter()
            .chain(running_unseen_code)
            .chain(unseen_themselves)
            .copied()
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use axle_hir_core::ids::TypeId;
    use axle_hir_core::positions::FieldIndex;
    use axle_hir_core::verdict::{FieldSlot, Wait};

    use super::*;

    const KEY: FieldPart = FieldPart::Whole(FieldSlot {
        origin: TypeId::new(1),
        index: FieldIndex::new(0),
    });
    const OTHER_KEY: FieldPart = FieldPart::Whole(FieldSlot {
        origin: TypeId::new(1),
        index: FieldIndex::new(1),
    });

    /// A program of `count` functions, each with a body.
    fn program_of(count: usize) -> HirProgram {
        let mut program = HirProgram::new();
        for _ in 0..count {
            program.push_function(Default::default());
        }
        program
    }

    /// Which functions of `program` may rebind `key`, by position.
    fn rebinding(writers: &FieldWriters, program: &HirProgram, part: FieldPart) -> Vec<bool> {
        let mut reach = CallerReach::of(writers, program);
        program
            .functions
            .iter()
            .map(|f| reach.may_rebind(f.id, part))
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
    /// `HirFunction::may_run_an_unseen_body` is removed: the first assertion then reads `[false, false]`.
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
                vec![expected, expected],
                "a native shim that {wait:?}, and its caller, may rebind a field only when it parks"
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
