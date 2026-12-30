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
//! Entry: filled while each body is walked. Exit: read once, after the last body,
//! through the [`CallerReach`](super::CallerReach) that closes it over
//! the call graph.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::verdict::FieldSlot;

use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind};
use axle_hir::stmt::{HirStmt, HirStmtKind};

use axle_sema_facts::ownership::retention::OwnershipFacts;

/// The functions that do something to an object's storage, told apart by whose
/// object it is.
#[derive(Default)]
pub(super) struct Doers {
    /// They do it to an object that may be anybody's: whoever runs them feels it.
    pub(super) anywhere: HashSet<FunctionId>,
    /// Constructors, on the object they are building. The object is new, so no view
    /// of it exists outside the constructor: a function that merely builds one feels
    /// nothing, and one that calls the body on its own object does.
    pub(super) own_object: HashSet<FunctionId>,
}

impl Doers {
    fn note(&mut self, function: FunctionId, target: Target) {
        match target {
            Target::Anybodys => self.anywhere.insert(function),
            Target::UnderConstruction => self.own_object.insert(function),
        };
    }
}

/// Whose object a write lands on.
#[derive(Clone, Copy)]
enum Target {
    Anybodys,
    /// The one the running constructor is building.
    UnderConstruction,
}

/// What the walked bodies say about which functions store into which fields.
#[derive(Default)]
pub(in crate::hir_passes::memory) struct FieldWriters {
    /// The functions that store into each field themselves.
    pub(super) stores: HashMap<FieldSlot, Doers>,
    /// The functions that may store into any field: they run code the walk
    /// cannot follow.
    pub(super) unbounded: HashSet<FunctionId>,
    /// The functions that call each callee, by callee id.
    pub(super) callers_of: HashMap<FunctionId, HashSet<FunctionId>>,
    /// The functions that build an object by running each constructor, by
    /// constructor id.
    pub(super) constructed_by: HashMap<FunctionId, HashSet<FunctionId>>,
    /// The constructors of the program.
    constructors: HashSet<FunctionId>,
    /// The functions that may release an object they did not allocate: one that
    /// overwrites a pointer-carrying place, runs a release statement or passes a
    /// pointer to a callee that takes it over.
    pub(super) releasers: Doers,
    /// The classes some class extends: a method call on one may run a
    /// descendant's override, a body the call does not name.
    overridable_classes: HashSet<TypeId>,
}

impl FieldWriters {
    /// A walk that has recorded nothing yet, where a method call on one of
    /// `overridable_classes` may run an override it does not name.
    pub(in crate::hir_passes::memory) fn over(
        overridable_classes: HashSet<TypeId>,
        constructors: HashSet<FunctionId>,
    ) -> Self {
        Self {
            overridable_classes,
            constructors,
            ..Default::default()
        }
    }

    /// The classes some class extends, handed back once the walk is over.
    pub(in crate::hir_passes::memory) fn into_overridable_classes(self) -> HashSet<TypeId> {
        self.overridable_classes
    }

    /// `function` evaluates `expr`; record what that node alone lets it write.
    pub(in crate::hir_passes::memory) fn note_expr(
        &mut self,
        function: FunctionId,
        expr: &HirExpr,
        facts: &OwnershipFacts,
    ) {
        let write = expr.field_write();
        let target = match write.as_ref() {
            Some(write) if self.builds(function, write.receiver) => Target::UnderConstruction,
            Some(_) | None => Target::Anybodys,
        };
        if let Some(write) = write {
            let storing = self.stores.entry(write.slot()).or_default();
            storing.note(function, target);
        }
        if expr.kind.runs_code_the_walk_cannot_follow() {
            self.unbounded.insert(function);
        }
        if let HirExprKind::Assign(assign) = &expr.kind {
            if !assign.value.ty.is_primitive_or_void() {
                self.releasers.note(function, target);
            }
        }
        if let HirExprKind::Call(call) = &expr.kind {
            self.note_call(function, facts, &call.target);
            let takes_over = call.args.iter().enumerate().any(|(i, arg)| {
                !arg.ty.is_primitive_or_void() && !facts.lends_arg(&call.target, i, &expr.ty)
            });
            if takes_over {
                self.releasers.note(function, Target::Anybodys);
            }
        }
        if expr.alloc_tier().is_some() {
            self.note_construction(function, expr.allocation_ctor_fid());
        }
    }

    /// Whether `receiver` is the object `function` is building.
    fn builds(&self, function: FunctionId, receiver: &HirExpr) -> bool {
        self.constructors.contains(&function)
            && matches!(receiver.peel_casts().kind, HirExprKind::SelfExpr)
    }

    /// `function` runs `stmt`; record what the statement alone lets it write.
    ///
    /// A monitor body runs beside other tasks, and a base constructor call runs a
    /// body the statement does not name.
    pub(in crate::hir_passes::memory) fn note_stmt(
        &mut self,
        function: FunctionId,
        stmt: &HirStmt,
    ) {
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
            self.releasers.note(function, Target::Anybodys);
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
            let constructs = matches!(target, HirCallTarget::Constructor(_));
            match constructs {
                true => self.add_construction(function, callee),
                false => self.add_edge(function, callee),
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
    pub(super) fn add_edge(&mut self, caller: FunctionId, callee: FunctionId) {
        self.callers_of.entry(callee).or_default().insert(caller);
    }

    /// `builder` runs the body of `constructor` on an object it makes.
    fn add_construction(&mut self, builder: FunctionId, constructor: FunctionId) {
        self.constructed_by
            .entry(constructor)
            .or_default()
            .insert(builder);
    }
}
