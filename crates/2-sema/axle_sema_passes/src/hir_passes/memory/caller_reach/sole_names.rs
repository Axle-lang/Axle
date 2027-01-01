//! The names whose object nothing else names, for as long as the name is read.
//!
//! `pack(from.data, mut out)` cannot touch `from` when no other argument leads to it. That
//! holds of a name that is **alone**:
//!
//! ```text
//!  a local    let from = new Buf();     built here, and the body gives it no second name
//!  a param    fn pack(src : Buf, …)     the body gives it none, and every call hands it an
//!                                       object that is alone there and given to it once;
//!                                       a function nothing calls is handed nothing
//! ```
//!
//! | The name is written | It stays alone |
//! |---|---|
//! | `from.data`, `from == other`, `return from` | yes |
//! | `f(from)`, when `f` neither keeps it nor hands it back | yes |
//! | `let b = from` | yes: `b` is the same name from there on |
//! | `b = from`, `[from]`, `c ? from : x`, a capture, a task, a callee that keeps it | no |
//!
//! A counted handle is never alone, since a count is a second name. Neither is an object of
//! a nullable type, which no reader asks about.
//!
//! Entry: the bodies a run may execute. Exit: read by
//! [`SeparateObjects`](super::separate_objects::SeparateObjects). Which way it errs: a
//! shape the table does not list gives the object a second name, and a parameter some call
//! cannot vouch for is not alone — a leak, never a release under a live view.

use std::collections::{HashMap, HashSet};
use std::ptr;

use axle_hir_core::ids::{FunctionId, LocalId};

use axle_hir::expr::{Binding, CaptureSource, HirCallExpr, HirExpr, HirExprKind, HirLValue};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::stmt::{HirStmt, HirStmtKind, HirVariableDecl};
use axle_hir::visitor::{
    walk_hir_expr, walk_hir_function, walk_hir_lvalue, walk_hir_stmt, HirVisit,
};

use axle_sema_ownership::handover::{CallerHandovers, Handed, UniqueHandovers};

use crate::hir_analyses::enumerated_calls::EnumeratedCalls;
use crate::hir_passes::memory::drop_insertion::program::callee_returns::CalleeReturns;

/// One parameter of one function.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct ParamSlot {
    function: FunctionId,
    position: usize,
}

impl ParamSlot {
    fn all_of(function: &HirFunction) -> impl Iterator<Item = Self> {
        let id = function.id;
        (0..function.params.len()).map(move |position| Self {
            function: id,
            position,
        })
    }
}

/// The names of each body that are alone, and what the others are second names of.
pub(super) struct SoleNames {
    bodies: HashMap<FunctionId, BodyNames>,
    params: UniqueHandovers<ParamSlot>,
}

impl SoleNames {
    pub(super) fn of(program: &HirProgram, callees: CalleeReturns<'_>) -> Self {
        let enumerated = EnumeratedCalls::build(program);
        let mut handovers = CallerHandovers::default();
        let mut bodies = HashMap::new();
        for function in program.iter_runnable_functions() {
            let calls_are_listed =
                enumerated.complete(function.id) && !function.kind.runs_without_a_call();
            for slot in ParamSlot::all_of(function) {
                match calls_are_listed {
                    true => handovers.list_every_site(slot),
                    false => handovers.reach_opaquely(slot),
                }
            }
            let mut scan = NameScan::of(function, callees);
            walk_hir_function(&mut scan, function);
            for site in &scan.sites {
                handovers.record(site.slot, scan.names.handed(function, site.given));
            }
            bodies.insert(function.id, scan.names);
        }
        Self {
            bodies,
            params: handovers.solve(),
        }
    }

    /// The name `value` reads in `function`, or the one that name was given first.
    pub(super) fn name_of(&self, function: &HirFunction, value: &HirExpr) -> Option<Binding> {
        let name = name_read_by(function, value.peel_object_casts())?;
        Some(self.bodies.get(&function.id)?.first_name(name))
    }

    /// Whether nothing but `name` names its object in `function`.
    pub(super) fn is_alone(&self, function: &HirFunction, name: Binding) -> bool {
        let handed = self
            .bodies
            .get(&function.id)
            .map_or(Handed::Unproven, |names| {
                names.handed(function, Given::Name(name))
            });
        match handed {
            Handed::Unique => true,
            Handed::Forwarded(slot) => self.params.verdict(slot).is_unique(),
            Handed::Unproven => false,
        }
    }
}

/// The binding `value` itself reads bare, `self` being the receiver's.
fn name_read_by(function: &HirFunction, value: &HirExpr) -> Option<Binding> {
    match value.kind {
        HirExprKind::SelfExpr => function.receiver_param().map(Binding::Param),
        _ => Binding::named_by(value),
    }
}

/// What the walk of one body says of its names.
#[derive(Default)]
struct BodyNames {
    /// The locals built by the body itself.
    built_here: HashSet<LocalId>,
    /// The first name of each local that only renames one.
    renames: HashMap<LocalId, Binding>,
    /// The first names whose object got a second name the walk does not follow.
    shared: HashSet<Binding>,
}

impl BodyNames {
    fn first_name(&self, name: Binding) -> Binding {
        match name {
            Binding::Local(local) => self.renames.get(&local).copied().unwrap_or(name),
            Binding::Param(_) => name,
        }
    }

    /// What `function` hands a parameter it gives `given` to.
    fn handed(&self, function: &HirFunction, given: Given) -> Handed<ParamSlot> {
        let name = match given {
            Given::NewObject => return Handed::Unique,
            Given::Name(name) if !self.shared.contains(&name) => name,
            Given::Name(_) | Given::Anything => return Handed::Unproven,
        };
        match name {
            Binding::Local(local) if self.built_here.contains(&local) => Handed::Unique,
            Binding::Local(_) => Handed::Unproven,
            Binding::Param(param) => {
                let position = function.params.iter().position(|p| p.id == param);
                position.map_or(Handed::Unproven, |position| {
                    Handed::Forwarded(ParamSlot {
                        function: function.id,
                        position,
                    })
                })
            }
        }
    }
}

/// What a call gives one parameter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Given {
    /// An object the argument itself builds.
    NewObject,
    /// The object of this first name, which no other argument of the call is.
    Name(Binding),
    Anything,
}

/// One argument of one call.
struct Site {
    slot: ParamSlot,
    given: Given,
}

/// The walk of one body.
struct NameScan<'a> {
    function: &'a HirFunction,
    callees: CalleeReturns<'a>,
    names: BodyNames,
    sites: Vec<Site>,
    /// The operands that read a name without giving its object a second one.
    only_read: HashSet<*const HirExpr>,
}

impl<'a> NameScan<'a> {
    fn of(function: &'a HirFunction, callees: CalleeReturns<'a>) -> Self {
        let mut scan = Self {
            function,
            callees,
            names: BodyNames::default(),
            sites: Vec::new(),
            only_read: HashSet::new(),
        };
        if let Some(result) = function.body.result.as_deref() {
            scan.mark_only_read(result);
        }
        scan
    }

    fn mark_only_read(&mut self, operand: &HirExpr) {
        self.only_read
            .insert(ptr::from_ref(operand.peel_object_casts()));
    }

    fn share(&mut self, name: Binding) {
        let first = self.names.first_name(name);
        self.names.shared.insert(first);
    }

    fn first_name(&self, value: &HirExpr) -> Option<Binding> {
        let name = name_read_by(self.function, value.peel_object_casts())?;
        Some(self.names.first_name(name))
    }

    /// Whether `value` is an object nothing named before it.
    fn builds_an_object(&self, value: &HirExpr) -> bool {
        let value = value.peel_object_casts();
        match value.alloc_tier() {
            Some(_) => !self.callees.facts.allocation_may_park_receiver(value),
            None => self.callees.hands_over_value(value),
        }
    }

    fn note_declaration(&mut self, decl: &HirVariableDecl) {
        let Some(init) = decl.init.as_ref() else {
            return;
        };
        if let Some(first) = self.first_name(init) {
            self.names.renames.insert(decl.local, first);
            self.mark_only_read(init);
        } else if self.builds_an_object(init) {
            self.names.built_here.insert(decl.local);
        }
    }

    /// A name `call` neither keeps nor hands back is only read by it.
    fn note_call(&mut self, expr: &HirExpr, call: &HirCallExpr) {
        let handed_back = match expr.ty.may_keep_an_object_alive() {
            true => self.callees.arguments_named_by(expr),
            false => Vec::new(),
        };
        for (position, arg) in call.args.iter().enumerate() {
            let comes_back = handed_back.iter().any(|named| ptr::eq(*named, arg));
            if !comes_back && !self.callees.retains_arg(&call.target, position) {
                self.mark_only_read(arg);
            }
        }
        let Some(function) = self.callees.facts.resolve(&call.target) else {
            return;
        };
        for (position, arg) in call.args.iter().enumerate() {
            let slot = ParamSlot { function, position };
            let given = self.given(arg, &call.args);
            self.sites.push(Site { slot, given });
        }
    }

    /// What `arg`, one of `args`, gives its parameter.
    fn given(&self, arg: &HirExpr, args: &[HirExpr]) -> Given {
        let Some(name) = self.first_name(arg) else {
            return match self.builds_an_object(arg) {
                true => Given::NewObject,
                false => Given::Anything,
            };
        };
        let times = args
            .iter()
            .filter(|other| self.first_name(other) == Some(name))
            .count();
        match times {
            1 => Given::Name(name),
            _ => Given::Anything,
        }
    }

    /// A launched call runs beside this body, which may use the names meanwhile.
    fn note_launch(&mut self, launched: &HirExpr) {
        let HirExprKind::Call(call) = &launched.kind else {
            return;
        };
        for arg in &call.args {
            if let Some(name) = self.first_name(arg) {
                self.share(name);
            }
        }
    }
}

impl HirVisit for NameScan<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            self.note_declaration(decl);
        }
        if let HirStmtKind::Return(Some(result)) = &stmt.kind {
            self.mark_only_read(result);
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Field(field) | HirExprKind::SafeField(field) = &expr.kind {
            self.mark_only_read(&field.receiver);
        }
        if let HirExprKind::CmpBinary(comparison) = &expr.kind {
            self.mark_only_read(&comparison.lhs);
            self.mark_only_read(&comparison.rhs);
        }
        if let HirExprKind::Call(call) = &expr.kind {
            self.note_call(expr, call);
        }
        for arg in self.callees.facts.allocation_ctor_args(expr) {
            if !arg.retains() {
                self.mark_only_read(arg.value);
            }
        }
        if let HirExprKind::Spawn(launch) = &expr.kind {
            self.note_launch(&launch.call);
        }
        if !self.only_read.contains(&ptr::from_ref(expr)) {
            if let Some(name) = name_read_by(self.function, expr) {
                self.share(name);
            }
        }
        walk_hir_expr(self, expr);
    }

    fn visit_lvalue(&mut self, target: &HirLValue) {
        if let HirLValue::Field { receiver, .. } = target {
            self.mark_only_read(receiver);
        }
        if let Some(stored) = Binding::stored_by(target) {
            self.share(stored);
        }
        walk_hir_lvalue(self, target);
    }

    fn visit_capture_source(&mut self, source: &CaptureSource) {
        let receiver = self.function.receiver_param().map(Binding::Param);
        let captured = Binding::captured_from(source).or(receiver);
        if let Some(name) = captured {
            self.share(name);
        }
    }
}
