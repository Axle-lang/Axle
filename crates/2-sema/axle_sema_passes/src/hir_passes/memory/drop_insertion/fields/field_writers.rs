//! Which functions may rebind an object field while they run.
//!
//! A view of a field's buffer, bound inside one function, is safe until
//! something stores a new buffer into that field: the store releases the old one
//! under the view. So the question a binding asks is whether the function that
//! holds it can reach a store of that field — directly, through a callee, or
//! through code it hands control to.
//!
//! The same walk answers a second question for a view of a whole field: may the
//! holder be released while the view lives. Releasing the holder runs its
//! destructor, which releases the field under the view, and a function that
//! overwrites any pointer-carrying place, frees explicitly or hands a value to a
//! callee that takes it over may do exactly that to the object the view was read
//! from.
//!
//! Which way it errs: a call that names no body, a function value, a lambda, a
//! launch, a suspension, a monitor, an address taken and a constructor the site
//! does not resolve each make the function a writer of **every** field. The
//! answer only ever grows, so a doubt keeps the field disqualified — a leak,
//! never a release under a live view.
//!
//! Entry: filled while each body is walked. Exit: read once, after the last
//! body, by the solve that decides eligibility.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::verdict::{FieldSlot, Wait};

use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::HirProgram;
use axle_hir::stmt::{HirStmt, HirStmtKind};

use axle_sema_facts::ownership::retention::OwnershipFacts;
use axle_sema_kernel::dataflow::propagate_bounded;

/// What the walked bodies say about which functions store into which fields.
#[derive(Default)]
pub(super) struct FieldWriters {
    /// The fields each function stores into itself, by function id.
    stores: HashMap<FunctionId, HashSet<FieldSlot>>,
    /// The functions that may store into any field: they run code the walk
    /// cannot follow.
    unbounded: HashSet<FunctionId>,
    /// The functions that call each callee, by callee id.
    callers_of: HashMap<FunctionId, HashSet<FunctionId>>,
    /// The functions that build an object by running each constructor, by
    /// constructor id.
    constructed_by: HashMap<FunctionId, HashSet<FunctionId>>,
    /// The constructors of the program.
    constructors: HashSet<FunctionId>,
    /// The fields a constructor stores into on the object it is building. The
    /// object is new, so no view of it exists outside the constructor and a
    /// function that merely builds one rebinds nothing it could be viewing.
    fresh_stores: HashMap<FunctionId, HashSet<FieldSlot>>,
    /// The constructors that overwrite a pointer-carrying field of the object
    /// they are building.
    fresh_releasers: HashSet<FunctionId>,
    /// The functions that may release an object they did not allocate: one that
    /// overwrites a pointer-carrying place, runs a release statement or passes a
    /// pointer to a callee that takes it over.
    releasers: HashSet<FunctionId>,
    /// The classes some class extends: a method call on one may run a
    /// descendant's override, a body the call does not name.
    overridable_classes: HashSet<TypeId>,
}

impl FieldWriters {
    /// A walk that has recorded nothing yet, where a method call on one of
    /// `overridable_classes` may run an override it does not name. The tables
    /// stay private: only the walk fills them.
    pub(super) fn over(
        overridable_classes: HashSet<TypeId>,
        constructors: HashSet<FunctionId>,
    ) -> Self {
        Self {
            overridable_classes,
            constructors,
            ..Default::default()
        }
    }

    /// The classes some class extends, as the walk was given them.
    pub(super) fn overridable_classes(&self) -> &HashSet<TypeId> {
        &self.overridable_classes
    }

    /// `function` evaluates `expr`; record what that node alone lets it write.
    pub(super) fn note_expr(
        &mut self,
        function: FunctionId,
        expr: &HirExpr,
        facts: &OwnershipFacts,
    ) {
        let builds_itself = |target: &HirExpr| {
            self.constructors.contains(&function)
                && matches!(target.peel_casts().kind, HirExprKind::SelfExpr)
        };
        let fresh = expr
            .field_write()
            .is_some_and(|write| builds_itself(write.receiver));
        if let Some(write) = expr.field_write() {
            let stores = match fresh {
                true => &mut self.fresh_stores,
                false => &mut self.stores,
            };
            stores.entry(function).or_default().insert(write.slot());
        }
        if expr.kind.runs_code_the_walk_cannot_follow() {
            self.unbounded.insert(function);
        }
        if let HirExprKind::Assign(assign) = &expr.kind {
            if !assign.value.ty.names_no_storage() {
                let releasers = match fresh {
                    true => &mut self.fresh_releasers,
                    false => &mut self.releasers,
                };
                releasers.insert(function);
            }
        }
        if let HirExprKind::Call(call) = &expr.kind {
            self.note_call(function, facts, &call.target);
            let takes_over = call.args.iter().enumerate().any(|(i, arg)| {
                !arg.ty.names_no_storage() && !facts.lends_arg(&call.target, i, &expr.ty)
            });
            if takes_over {
                self.releasers.insert(function);
            }
        }
        if let HirExprKind::HeapAlloc(site)
        | HirExprKind::StackAlloc(site)
        | HirExprKind::SharedAlloc(site) = &expr.kind
        {
            self.note_construction(function, site.ctor_fid);
        }
        if let HirExprKind::ArenaAlloc(site) = &expr.kind {
            self.note_construction(function, site.ctor_fid);
        }
    }

    /// `function` runs `stmt`; record what the statement alone lets it write.
    ///
    /// A monitor body runs beside other tasks, and a base constructor call runs a
    /// body the statement does not name.
    pub(super) fn note_stmt(&mut self, function: FunctionId, stmt: &HirStmt) {
        if matches!(
            stmt.kind,
            HirStmtKind::Synchronized(_) | HirStmtKind::SuperCall(_)
        ) {
            self.unbounded.insert(function);
        }
        if matches!(
            stmt.kind,
            HirStmtKind::Free(_)
                | HirStmtKind::FreeArray { .. }
                | HirStmtKind::StringFree(_)
                | HirStmtKind::StackDtor { .. }
                | HirStmtKind::DropOwnedObject { .. }
                | HirStmtKind::DropTraitObject { .. }
                | HirStmtKind::DropEnumPayload { .. }
                | HirStmtKind::DropArray { .. }
                | HirStmtKind::DropClosureEnv { .. }
                | HirStmtKind::ReclaimSlot { .. }
        ) {
            self.releasers.insert(function);
        }
    }

    /// `function` calls `target`: an edge when it names a body, a writer of
    /// everything when it names none and may still run user code.
    fn note_call(&mut self, function: FunctionId, facts: &OwnershipFacts, target: &HirCallTarget) {
        if let HirCallTarget::Method { class, .. } = target {
            if self.overridable_classes.contains(class) {
                self.unbounded.insert(function);
                return;
            }
        }
        if let Some(callee) = facts.resolve(target).map(FunctionId::new) {
            match target {
                HirCallTarget::Constructor(_) => self.add_construction(function, callee),
                HirCallTarget::TraitMethod { .. }
                | HirCallTarget::Indirect(_)
                | HirCallTarget::Function(_)
                | HirCallTarget::Method { .. }
                | HirCallTarget::Builtin(_)
                | HirCallTarget::VectorBuiltin { .. }
                | HirCallTarget::Import(_) => self.add_edge(function, callee),
            }
            return;
        }
        match target {
            // Each may run a user body the walk cannot name.
            HirCallTarget::TraitMethod { .. }
            | HirCallTarget::Indirect(_)
            | HirCallTarget::Function(_)
            | HirCallTarget::Method { .. }
            | HirCallTarget::Constructor(_) => {
                self.unbounded.insert(function);
            }
            // These run no user body.
            HirCallTarget::Builtin(_)
            | HirCallTarget::VectorBuiltin { .. }
            | HirCallTarget::Import(_) => {}
        }
    }

    /// `function` builds an object, running `constructor` when the site resolved
    /// one. A site with none may run an ancestor's, which the walk cannot name.
    fn note_construction(&mut self, function: FunctionId, constructor: Option<FunctionId>) {
        match constructor {
            Some(callee) => self.add_construction(function, callee),
            None => {
                self.unbounded.insert(function);
            }
        }
    }

    /// `caller` runs the body of function `callee`.
    fn add_edge(&mut self, caller: FunctionId, callee: FunctionId) {
        self.callers_of.entry(callee).or_default().insert(caller);
    }

    /// `builder` runs the body of `constructor` on an object it makes.
    fn add_construction(&mut self, builder: FunctionId, constructor: FunctionId) {
        self.constructed_by
            .entry(constructor)
            .or_default()
            .insert(builder);
    }

    /// The functions that may store into `key` while they run, as a mask over
    /// `program.functions`: a function that stores it, one that may store
    /// anything, and every caller of either.
    ///
    /// A callee with no body in this build is a writer of everything, unless it
    /// is a native shim that returns, which cannot reach an Axle field. A shim
    /// declared `@wait(parks)` is a writer of everything too: while the task is
    /// parked another one runs and stores.
    pub(super) fn may_rebind(&self, program: &HirProgram, key: FieldSlot) -> Vec<bool> {
        let storing = |stores: &HashMap<FunctionId, HashSet<FieldSlot>>| -> Vec<FunctionId> {
            stores
                .iter()
                .filter(|(_, fields)| fields.contains(&key))
                .map(|(function, _)| *function)
                .collect()
        };
        self.reaching_callers(
            program,
            Seeds {
                anywhere: storing(&self.stores),
                own_object: storing(&self.fresh_stores),
            },
        )
    }

    /// The functions that may release an object while they run, as a mask over
    /// `program.functions`: a releaser, a function that may run anything, and
    /// every caller of either.
    pub(super) fn may_release_a_holder(&self, program: &HirProgram) -> Vec<bool> {
        self.reaching_callers(
            program,
            Seeds {
                anywhere: self.releasers.iter().copied().collect(),
                own_object: self.fresh_releasers.iter().copied().collect(),
            },
        )
    }

    /// The seeds, the functions that may run anything, and every caller of
    /// either, as a mask over `program.functions`.
    ///
    /// A seed of the object a constructor is building reaches its callers but
    /// not the functions that build an object with it.
    fn reaching_callers(&self, program: &HirProgram, seeds: Seeds) -> Vec<bool> {
        let runs_unseen_code = |callee: FunctionId| {
            program.functions.get(callee.0 as usize).is_none_or(|f| {
                match (f.holds_a_body(), f.is_native, f.wait) {
                    (true, _, _) => false,
                    (false, false, _) => true,
                    // A shim cannot reach an Axle field itself, but one that
                    // parks the task lets another task store into it meanwhile.
                    (false, true, Wait::Parks) => true,
                    (false, true, Wait::Returns) => false,
                }
            })
        };
        let callers_of_unseen = self
            .callers_of
            .iter()
            .chain(&self.constructed_by)
            .filter(|(callee, _)| runs_unseen_code(**callee))
            .flat_map(|(_, callers)| callers.iter().copied());
        let anywhere: Vec<u32> = seeds
            .anywhere
            .into_iter()
            .chain(self.unbounded.iter().copied())
            .chain(callers_of_unseen)
            .map(|function| function.0)
            .collect();
        let count = program.functions.len();
        let mut mask = propagate_bounded(count, anywhere, |index| {
            let function = FunctionId::new(index);
            self.callers_of
                .get(&function)
                .into_iter()
                .chain(self.constructed_by.get(&function))
                .flatten()
                .map(|caller| caller.0)
                .collect::<Vec<u32>>()
        });
        let own_object = seeds.own_object.into_iter().map(|function| function.0);
        let through_calls = propagate_bounded(count, own_object, |index| {
            self.callers_of
                .get(&FunctionId::new(index))
                .into_iter()
                .flatten()
                .map(|caller| caller.0)
                .collect::<Vec<u32>>()
        });
        for (reached, other) in mask.iter_mut().zip(through_calls) {
            *reached |= other;
        }
        mask
    }
}

/// The functions a reach query starts from.
struct Seeds {
    /// Functions whose effect is felt by whoever runs them.
    anywhere: Vec<FunctionId>,
    /// Constructors whose effect lands on the object they build: felt by their
    /// callers, not by the functions that construct an object with them.
    own_object: Vec<FunctionId>,
}

#[cfg(test)]
mod tests {
    use axle_hir::program::HirFunction;

    use super::*;

    const KEY: FieldSlot = FieldSlot {
        origin: TypeId::new(1),
        index: 0,
    };
    const OTHER_KEY: FieldSlot = FieldSlot {
        origin: TypeId::new(1),
        index: 1,
    };

    /// A program of `count` functions, each with a body.
    fn program_of(count: usize) -> HirProgram {
        let mut program = HirProgram::new();
        for _ in 0..count {
            program.push_function(Default::default());
        }
        program
    }

    #[test]
    fn test_field_writers_store_reaches_its_callers_and_no_one_else() {
        let program = program_of(3);
        let mut writers = FieldWriters::default();
        writers
            .stores
            .entry(FunctionId::new(2))
            .or_default()
            .insert(KEY);
        writers.add_edge(FunctionId::new(1), FunctionId::new(2));
        assert_eq!(
            writers.may_rebind(&program, KEY),
            vec![false, true, true],
            "the storing function and its caller may rebind the field; a bystander may not"
        );
        assert_eq!(
            writers.may_rebind(&program, OTHER_KEY),
            vec![false, false, false],
            "a store of one field says nothing about another"
        );
    }

    /// A native shim that parks the task lets another task store into any field
    /// while the caller waits, so the caller may rebind it; the same shim that
    /// returns reaches no Axle field. Reddens when the `Wait::Parks` arm of
    /// `runs_unseen_code` is removed: the first assertion then reads `[false, false]`.
    #[test]
    fn test_field_writers_parking_native_callee_rebinds_every_field() {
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
                writers.may_rebind(&program, KEY),
                vec![expected, false],
                "a caller of a native shim that {wait:?} may rebind a field only when it parks"
            );
        }
    }

    #[test]
    fn test_field_writers_unbounded_function_rebinds_every_field() {
        let program = program_of(2);
        let mut writers = FieldWriters::default();
        writers.unbounded.insert(FunctionId::new(1));
        assert_eq!(writers.may_rebind(&program, OTHER_KEY), vec![false, true]);
    }

    #[test]
    fn test_field_writers_call_to_a_function_with_no_body_makes_the_caller_unbounded() {
        let program = program_of(1);
        let mut writers = FieldWriters::default();
        writers.add_edge(FunctionId::new(0), FunctionId::new(9));
        assert_eq!(
            writers.may_rebind(&program, KEY),
            vec![true],
            "a callee the program holds no function for may run anything"
        );
    }

    #[test]
    fn test_field_writers_edge_to_a_pure_body_leaves_the_caller_clear() {
        let program = program_of(2);
        let mut writers = FieldWriters::default();
        writers.add_edge(FunctionId::new(0), FunctionId::new(1));
        assert_eq!(writers.may_rebind(&program, KEY), vec![false, false]);
    }
}
