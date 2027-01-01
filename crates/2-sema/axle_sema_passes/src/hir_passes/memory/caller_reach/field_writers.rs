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
//! A trait call runs one body among the declarers of its slot, and counts as a call to
//! each of them.
//!
//! Which way it errs: a call whose bodies are not all known, a function value, a lambda, a
//! launch, a suspension, a monitor and a constructor the site does not resolve
//! each make the function a writer of **every** field. The answer only ever
//! grows, so a doubt keeps the field disqualified — a leak, never a release under
//! a live view.
//!
//! An address taken of a field makes the function a writer of **that** field. Any
//! other address writes none: a store through a pointer releases nothing it
//! replaces, so no view is lost by it.
//!
//! Entry: a lowered program, walked once. Exit: read after the last body,
//! through the [`CallerReach`](super::reach::CallerReach) that closes it over
//! the call graph.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::FunctionId;
use axle_hir_core::verdict::{FieldSlot, HirFunctionKind};

use axle_hir::expr::{ExprWrite, HirCallTarget, HirExpr, HirExprKind, HirLValue};
use axle_hir::program::HirProgram;
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, walk_hir_function, walk_hir_stmt, HirVisit};

use axle_sema_facts::ownership::retention::OwnershipFacts;

/// The functions that do something to an object's storage, told apart by whose
/// object it is.
#[derive(Default)]
pub(super) struct ActingFunctions {
    /// They do it to an object that may be anybody's: whoever runs them feels it.
    pub(super) anywhere: HashSet<FunctionId>,
    /// Constructors, on the object they are building. The object is new, so no view
    /// of it exists outside the constructor: a function that merely builds one feels
    /// nothing, and one that calls the body on its own object does.
    pub(super) own_object: HashSet<FunctionId>,
}

impl ActingFunctions {
    fn note(&mut self, function: FunctionId, target: Target) {
        match target {
            Target::OfAnyone => self.anywhere.insert(function),
            Target::UnderConstruction => self.own_object.insert(function),
        };
    }
}

/// What the running of some code may take away from a place it does not own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::hir_passes::memory) enum Freed {
    /// An object, which its counted handles or the place that owns it kept alive.
    Object,
    /// Any storage: an object, an array of numbers or a text as well.
    Storage,
}

/// Whose object a write lands on.
#[derive(Clone, Copy)]
enum Target {
    OfAnyone,
    /// The one the running constructor is building.
    UnderConstruction,
}

/// What a store replaces in a field.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(in crate::hir_passes::memory) enum FieldPart {
    /// All it holds: `h.kids = …`.
    Whole(FieldSlot),
    /// What one slot of the buffer it holds names: `h.kids[i] = …`.
    Element(FieldSlot),
}

impl FieldPart {
    /// What `expr` itself stores into, with the object the field belongs to.
    pub(super) fn stored_by(expr: &HirExpr) -> Option<(Self, &HirExpr)> {
        if let Some(write) = expr.field_write() {
            return Some((Self::Whole(write.slot()), write.receiver));
        }
        let HirExprKind::Assign(store) = &expr.kind else {
            return None;
        };
        let HirLValue::Index { receiver, .. } = &store.target else {
            return None;
        };
        let HirExprKind::Field(buffer) = &receiver.peel_transparent().kind else {
            return None;
        };
        let field = FieldSlot {
            origin: buffer.origin,
            index: buffer.index,
        };
        Some((Self::Element(field), &buffer.receiver))
    }
}

/// The body a call or a `new` runs, as far as the program names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum BodyRun {
    /// No user code.
    Nothing,
    /// This function, on objects the caller has.
    Called(FunctionId),
    /// One of these, on objects the caller has: the declarers a trait call may reach.
    OneOf(Vec<FunctionId>),
    /// This constructor, on an object it is given to build.
    Building(FunctionId),
    /// A user body nobody can name here.
    Unnamed,
}

/// What the walked bodies say about which functions store into which fields.
#[derive(Default)]
pub(in crate::hir_passes::memory) struct FieldWriters {
    /// The functions that store into each part of a field themselves.
    pub(super) stores: HashMap<FieldPart, ActingFunctions>,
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
    pub(super) releasers: ActingFunctions,
    /// Those, and the functions that overwrite an array or a text some place holds.
    pub(super) storage_releasers: ActingFunctions,
}

impl FieldWriters {
    /// What every body a run of `program` may execute does itself.
    pub(in crate::hir_passes::memory) fn of(program: &HirProgram, facts: &OwnershipFacts) -> Self {
        let mut writers = Self {
            constructors: program
                .iter_runnable_functions()
                .filter(|f| matches!(f.kind, HirFunctionKind::Constructor { .. }))
                .map(|f| f.id)
                .collect(),
            ..Default::default()
        };
        for f in program.iter_runnable_functions() {
            let mut body = BodyWalk {
                writers: &mut writers,
                function: f.id,
                facts,
            };
            walk_hir_function(&mut body, f);
        }
        writers
    }

    /// `function` evaluates `expr`; record what that node alone lets it write.
    fn note_expr(&mut self, function: FunctionId, expr: &HirExpr, facts: &OwnershipFacts) {
        let store = FieldPart::stored_by(expr);
        let target = match store {
            Some((_, holder)) if self.builds(function, holder) => Target::UnderConstruction,
            Some(_) | None => Target::OfAnyone,
        };
        if let Some((part, _)) = store {
            self.stores.entry(part).or_default().note(function, target);
        }
        if expr.kind.runs_code_the_walk_cannot_follow() {
            self.unbounded.insert(function);
        }
        if Self::releases_a_holder_itself(expr, facts) {
            self.releasers.note(function, target);
        }
        if Self::frees_storage_itself(expr, facts) {
            self.storage_releasers.note(function, target);
        }
        match self.body_run_by(expr, facts) {
            BodyRun::Nothing => {}
            BodyRun::Called(callee) => self.add_edge(function, callee),
            BodyRun::OneOf(callees) => {
                for callee in callees {
                    self.add_edge(function, callee);
                }
            }
            BodyRun::Building(constructor) => self.add_construction(function, constructor),
            BodyRun::Unnamed => {
                self.unbounded.insert(function);
            }
        }
    }

    /// Whether `receiver` is the object `function` is building.
    fn builds(&self, function: FunctionId, receiver: &HirExpr) -> bool {
        self.constructors.contains(&function)
            && matches!(receiver.peel_casts().kind, HirExprKind::SelfExpr)
    }

    /// Whether `stmt` itself runs code the walk cannot follow: a monitor body runs
    /// beside other tasks, and a base constructor call runs a body the statement does
    /// not name.
    pub(super) fn runs_unseen_code_itself(stmt: &HirStmt) -> bool {
        matches!(
            stmt.kind,
            HirStmtKind::Synchronized(_) | HirStmtKind::SuperCall(_)
        )
    }

    /// `function` runs `stmt`; record what the statement alone lets it write.
    fn note_stmt(&mut self, function: FunctionId, stmt: &HirStmt) {
        if Self::runs_unseen_code_itself(stmt) {
            self.unbounded.insert(function);
        }
        if stmt.kind.releases_what_a_place_holds() {
            self.releasers.note(function, Target::OfAnyone);
            self.storage_releasers.note(function, Target::OfAnyone);
        }
    }

    /// Whether evaluating `expr` itself, its operands and the body it runs aside, may
    /// release an object some other place holds: a store over a value that can keep
    /// one alive, or a call that takes such a value over. A store of `null` has the type
    /// of the literal, and the place it empties the type of the store. A struct of plain
    /// data keeps nothing alive.
    pub(super) fn releases_a_holder_itself(expr: &HirExpr, facts: &OwnershipFacts) -> bool {
        if let HirExprKind::Assign(store) = &expr.kind {
            let types = [&store.value.ty, &expr.ty];
            return types
                .into_iter()
                .any(|ty| ty.may_keep_an_object_alive() && !facts.names_no_storage(ty));
        }
        let HirExprKind::Call(call) = &expr.kind else {
            return false;
        };
        call.args.iter().enumerate().any(|(index, arg)| {
            arg.ty.may_keep_an_object_alive() && !facts.lends_arg(&call.target, index, &expr.ty)
        })
    }

    /// Whether evaluating `expr` itself, its operands and the body it runs aside, may free
    /// an object, an array or a text some other place holds.
    ///
    /// A store over a name frees what that name had alone, which no other place holds.
    pub(super) fn frees_storage_itself(expr: &HirExpr, facts: &OwnershipFacts) -> bool {
        let overwrites_storage = match expr.kind.write() {
            Some(ExprWrite::Place(
                HirLValue::Field { .. } | HirLValue::Index { .. } | HirLValue::Deref(_),
            )) => !facts.names_no_storage(&expr.ty),
            Some(
                ExprWrite::Place(HirLValue::Local(_) | HirLValue::Param(_) | HirLValue::Error)
                | ExprWrite::AddrOf(_),
            )
            | None => false,
        };
        overwrites_storage || Self::releases_a_holder_itself(expr, facts)
    }

    /// Which body evaluating `expr` itself runs, its operands aside.
    pub(super) fn body_run_by(&self, expr: &HirExpr, facts: &OwnershipFacts) -> BodyRun {
        if let HirExprKind::Call(call) = &expr.kind {
            return self.body_called(&call.target, facts);
        }
        match (expr.alloc_tier(), expr.allocation_ctor_fid()) {
            (None, _) => BodyRun::Nothing,
            (Some(_), Some(constructor)) => BodyRun::Building(constructor),
            // It may be an ancestor's, which the site does not name.
            (Some(_), None) => BodyRun::Unnamed,
        }
    }

    fn body_called(&self, target: &HirCallTarget, facts: &OwnershipFacts) -> BodyRun {
        let named = facts.resolve(target);
        match (target, named) {
            (HirCallTarget::Constructor(_), Some(callee)) => BodyRun::Building(callee),
            (_, Some(callee)) => BodyRun::Called(callee),
            (HirCallTarget::TraitMethod { .. }, None) => facts
                .bodies_of_a_trait_call(target)
                .map_or(BodyRun::Unnamed, BodyRun::OneOf),
            (
                HirCallTarget::Indirect(_)
                | HirCallTarget::Function(_)
                | HirCallTarget::Method { .. }
                | HirCallTarget::Constructor(_),
                None,
            ) => BodyRun::Unnamed,
            (
                HirCallTarget::Builtin(_)
                | HirCallTarget::VectorBuiltin { .. }
                | HirCallTarget::Import(_),
                None,
            ) => BodyRun::Nothing,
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

/// The walk of one body.
struct BodyWalk<'a> {
    writers: &'a mut FieldWriters,
    function: FunctionId,
    facts: &'a OwnershipFacts,
}

impl HirVisit for BodyWalk<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        self.writers.note_stmt(self.function, stmt);
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        self.writers.note_expr(self.function, expr, self.facts);
        walk_hir_expr(self, expr);
    }
}
