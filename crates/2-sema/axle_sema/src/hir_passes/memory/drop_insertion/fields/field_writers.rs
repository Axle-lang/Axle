//! Which functions may rebind an object field while they run.
//!
//! A view of a field's buffer, bound inside one function, is safe until
//! something stores a new buffer into that field: the store releases the old one
//! under the view. So the question a binding asks is whether the function that
//! holds it can reach a store of that field — directly, through a callee, or
//! through code it hands control to.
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

use axle_hir::{
    FunctionId, HirCallTarget, HirExpr, HirExprKind, HirProgram, HirStmt, HirStmtKind, TypeId,
};
use axle_hir_facts::ownership::retention::OwnershipFacts;

use axle_sema_kernel::dataflow::propagate_bounded;

use super::accessor_views::FieldKey;

/// What the walked bodies say about which functions store into which fields.
#[derive(Default)]
pub(super) struct FieldWriters {
    /// The fields each function stores into itself, by function id.
    stores: HashMap<u32, HashSet<FieldKey>>,
    /// The functions that may store into any field: they run code the walk
    /// cannot follow.
    unbounded: HashSet<u32>,
    /// The functions that call each callee, by callee id.
    callers_of: HashMap<u32, HashSet<u32>>,
    /// The classes some class extends: a method call on one may run a
    /// descendant's override, a body the call does not name.
    overridable_classes: HashSet<TypeId>,
}

impl FieldWriters {
    /// A walk that has recorded nothing yet, where a method call on one of
    /// `overridable_classes` may run an override it does not name. The tables
    /// stay private: only the walk fills them.
    pub(super) fn over(overridable_classes: HashSet<TypeId>) -> Self {
        Self {
            overridable_classes,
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
        if let Some(write) = expr.field_write() {
            self.stores
                .entry(function.0)
                .or_default()
                .insert((write.origin, write.index));
        }
        if runs_code_the_walk_cannot_follow(&expr.kind) {
            self.unbounded.insert(function.0);
        }
        if let HirExprKind::Call(call) = &expr.kind {
            self.note_call(function, facts, &call.target);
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
            self.unbounded.insert(function.0);
        }
    }

    /// `function` calls `target`: an edge when it names a body, a writer of
    /// everything when it names none and may still run user code.
    fn note_call(&mut self, function: FunctionId, facts: &OwnershipFacts, target: &HirCallTarget) {
        if let HirCallTarget::Method { class, .. } = target {
            if self.overridable_classes.contains(class) {
                self.unbounded.insert(function.0);
                return;
            }
        }
        if let Some(callee) = facts.resolve(target) {
            self.add_edge(function, callee);
            return;
        }
        match target {
            // Each may run a user body the walk cannot name.
            HirCallTarget::TraitMethod { .. }
            | HirCallTarget::Indirect(_)
            | HirCallTarget::Function(_)
            | HirCallTarget::Method { .. }
            | HirCallTarget::Constructor(_) => {
                self.unbounded.insert(function.0);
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
            Some(callee) => self.add_edge(function, callee.0),
            None => {
                self.unbounded.insert(function.0);
            }
        }
    }

    /// `caller` runs the body of function `callee`.
    fn add_edge(&mut self, caller: FunctionId, callee: u32) {
        self.callers_of.entry(callee).or_default().insert(caller.0);
    }

    /// The functions that may store into `key` while they run, as a mask over
    /// `program.functions`: a function that stores it, one that may store
    /// anything, and every caller of either.
    ///
    /// A callee with no body in this build is a writer of everything, unless it
    /// is a native shim, which cannot reach an Axle field.
    pub(super) fn may_rebind(&self, program: &HirProgram, key: FieldKey) -> Vec<bool> {
        let runs_unseen_code = |callee: u32| {
            program
                .functions
                .get(callee as usize)
                .is_none_or(|f| !f.holds_a_body() && !f.is_native)
        };
        let storing = self
            .stores
            .iter()
            .filter(|(_, fields)| fields.contains(&key))
            .map(|(function, _)| *function);
        let callers_of_unseen = self
            .callers_of
            .iter()
            .filter(|(callee, _)| runs_unseen_code(**callee))
            .flat_map(|(_, callers)| callers.iter().copied());
        let seeds: Vec<u32> = storing
            .chain(self.unbounded.iter().copied())
            .chain(callers_of_unseen)
            .collect();
        propagate_bounded(program.functions.len(), seeds, |function| {
            self.callers_of
                .get(&function)
                .into_iter()
                .flatten()
                .copied()
                .collect::<Vec<u32>>()
        })
    }
}

/// `true` when evaluating `kind` hands control to code whose stores the walk of
/// this body cannot see: another task, a function value, a closure, or an
/// address through which anything may be written.
fn runs_code_the_walk_cannot_follow(kind: &HirExprKind) -> bool {
    kind.hands_off_to_another_task()
        || matches!(
            kind,
            HirExprKind::AddrOf(_)
                | HirExprKind::Lambda(_)
                | HirExprKind::Closure(_)
                | HirExprKind::FnValue(_)
                | HirExprKind::EnvCapture(_)
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: FieldKey = (TypeId::new(1), 0);
    const OTHER_KEY: FieldKey = (TypeId::new(1), 1);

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
        writers.stores.entry(2).or_default().insert(KEY);
        writers.add_edge(FunctionId::new(1), 2);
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

    #[test]
    fn test_field_writers_unbounded_function_rebinds_every_field() {
        let program = program_of(2);
        let mut writers = FieldWriters::default();
        writers.unbounded.insert(1);
        assert_eq!(writers.may_rebind(&program, OTHER_KEY), vec![false, true]);
    }

    #[test]
    fn test_field_writers_call_to_a_function_with_no_body_makes_the_caller_unbounded() {
        let program = program_of(1);
        let mut writers = FieldWriters::default();
        writers.add_edge(FunctionId::new(0), 9);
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
        writers.add_edge(FunctionId::new(0), 1);
        assert_eq!(writers.may_rebind(&program, KEY), vec![false, false]);
    }
}
