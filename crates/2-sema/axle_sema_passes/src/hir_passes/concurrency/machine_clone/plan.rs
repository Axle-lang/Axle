//! Which functions get a machine clone, and the id each clone takes.
//!
//! A function is cloned when a `spawn` runs it or a clone awaits it, when its
//! frame form is `Machine`, and when every free function it awaits through a
//! call is cloned too: a clone whose callee has none would have no machine to
//! await. That last condition is a greatest fixpoint, solved as the reach of its
//! complement: whoever awaits a function that gets no clone gets none.
//!
//! # Which way "conservative" runs
//!
//! A function this plan declines keeps its stack: memory, never correctness.
//! Declined beside a frame form other than `Machine`:
//!
//! - a function no call can await ([`suspending::cut_refusal`]) or whose body is
//!   not the source's own and emitted here (a native, a carried or a template
//!   body, or one bound to another symbol); the entry point is never a machine.
//!   A method is cloned too, but no method slot names a clone: only a `spawn`
//!   and an awaiting clone do;
//! - a body holding an arena allocation or a function value that may carry an
//!   environment: both are released at a scope exit, and a machine leaves its
//!   scopes at every wait;
//! - a body that may release an object whose destructor lets another task run
//!   ([`WaitingTeardowns`]): this stage precedes the teardowns that would call
//!   it, so the frame form cannot see them yet.
//!
//! Entry: the built HIR and its suspension fact. Exit: the plan; the program
//! is unchanged.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use axle_hir_core::ids::FunctionId;
use axle_hir_core::verdict::{FrameForm, StackReason, UnawaitableCall};

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::query::probes;
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_expr_on_frame, HirVisit};

use axle_sema_facts::call::from_hir::TraitPolicy;
use axle_sema_facts::call::suspending::{self, SiteWait, SuspendingFrames};
use axle_sema_kernel::dataflow::{self, Entry};

use crate::hir_checks::closure_capture;

use super::waiting_teardowns::WaitingTeardowns;

/// The functions to clone, each with the id its clone takes.
pub(super) struct ClonePlan {
    /// Natural function → its clone. Ordered by the natural id, which is the
    /// order the clones are appended in, so the ids follow the table.
    clone_of: BTreeMap<FunctionId, FunctionId>,
    /// Why each other function a `spawn` or a clone would run gets none.
    refused: BTreeMap<FunctionId, CloneRefusal>,
}

/// Why a function that waits, reached from a `spawn`, gets no clone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CloneRefusal {
    /// Its frame form is a stack.
    KeepsAStack(StackReason),
    /// Nothing could `await` the clone where the function is called.
    CannotBeAwaited(UnawaitableCall),
    /// The body is not one this build writes.
    NoBodyToCopy,
    /// It may release an object whose destructor lets another task run.
    ReleaseMayWait,
    /// It holds an arena allocation or a captured environment.
    HoldsScopedStorage,
    /// Its clone would await this function, which gets none.
    AwaitsAFunctionWithoutOne(FunctionId),
}

/// The functions reached from the spawns, each judged on its own.
#[derive(Default)]
struct Reached {
    /// Those that may be cut, with the callees their clone would await.
    callees: HashMap<FunctionId, Vec<FunctionId>>,
    refused: BTreeMap<FunctionId, CloneRefusal>,
}

impl ClonePlan {
    /// The plan for `program`. `None` when it cannot be drawn whole: the call
    /// graph cannot be built, or a clone would have no id left to take.
    pub(super) fn of(
        program: &HirProgram,
        frames: &SuspendingFrames,
        traits: TraitPolicy<'_>,
    ) -> Option<ClonePlan> {
        let planner = Planner {
            program,
            frames,
            traits,
            teardowns: WaitingTeardowns::of(program, frames, traits).ok()?,
        };
        let Reached {
            callees,
            mut refused,
        } = planner.reached_from_spawns();
        refused.extend(struck_by_a_callee(&callees));
        let cloned: BTreeSet<FunctionId> = callees
            .into_keys()
            .filter(|fid| !refused.contains_key(fid))
            .collect();
        let first = program.functions.len();
        let clone_of = cloned
            .into_iter()
            .enumerate()
            .map(|(k, natural)| {
                let id = u32::try_from(first.checked_add(k)?).ok()?;
                Some((natural, FunctionId::new(id)))
            })
            .collect::<Option<_>>()?;
        Some(ClonePlan { clone_of, refused })
    }

    /// Whether the plan clones nothing.
    pub(super) fn is_empty(&self) -> bool {
        self.clone_of.is_empty()
    }

    /// The clone of `natural`, when the plan cuts one.
    pub(super) fn clone_of(&self, natural: FunctionId) -> Option<FunctionId> {
        self.clone_of.get(&natural).copied()
    }

    /// Each function that waits and gets no clone, with the reason.
    pub(super) fn refusals(&self) -> impl Iterator<Item = (FunctionId, CloneRefusal)> + '_ {
        self.refused.iter().map(|(&fid, &refusal)| (fid, refusal))
    }

    /// Each natural function with the id its clone takes, in append order.
    pub(super) fn pairs(&self) -> impl Iterator<Item = (FunctionId, FunctionId)> + '_ {
        self.clone_of
            .iter()
            .map(|(&natural, &clone)| (natural, clone))
    }
}

/// The context every step of the plan reads.
struct Planner<'a> {
    program: &'a HirProgram,
    frames: &'a SuspendingFrames,
    traits: TraitPolicy<'a>,
    teardowns: WaitingTeardowns,
}

impl Planner<'_> {
    /// The functions a pooled `spawn` runs, and every function their clones
    /// would await, judged one by one. One that never waits is neither cut nor
    /// refused: it has nothing to cut.
    fn reached_from_spawns(&self) -> Reached {
        let mut reached = Reached::default();
        let mut pending: Vec<FunctionId> = self.spawned_functions();
        let mut seen: HashSet<FunctionId> = HashSet::new();
        while let Some(fid) = pending.pop() {
            let waits = self.frames.frame_form(fid) != FrameForm::RunsToCompletion;
            if !waits || !seen.insert(fid) {
                continue;
            }
            let Some(f) = self.program.try_function(fid) else {
                continue;
            };
            if let Some(refusal) = self.refusal(f) {
                reached.refused.insert(fid, refusal);
                continue;
            }
            let callees = self.awaited_callees(f);
            pending.extend(callees.iter().copied());
            reached.callees.insert(fid, callees);
        }
        reached
    }

    /// Why `f` gets no clone, before its callees are asked.
    fn refusal(&self, f: &HirFunction) -> Option<CloneRefusal> {
        if let FrameForm::NeedsStack(reason) = self.frames.frame_form(f.id) {
            return Some(CloneRefusal::KeepsAStack(reason));
        }
        if let Some(call) = suspending::cut_refusal(self.program, f) {
            return Some(CloneRefusal::CannotBeAwaited(call));
        }
        if !has_a_body_to_copy(f) {
            return Some(CloneRefusal::NoBodyToCopy);
        }
        if self.teardowns.may_run_in(f.id) {
            return Some(CloneRefusal::ReleaseMayWait);
        }
        holds_what_a_wait_would_release(f).then_some(CloneRefusal::HoldsScopedStorage)
    }

    /// Every function a pooled `spawn` names, in any body.
    fn spawned_functions(&self) -> Vec<FunctionId> {
        let mut walk = SpawnedFunctions {
            program: self.program,
            found: Vec::new(),
        };
        for f in &self.program.functions {
            walk_hir_block(&mut walk, &f.body);
        }
        walk.found
    }

    /// The functions `f`'s clone awaits through a call.
    fn awaited_callees(&self, f: &HirFunction) -> Vec<FunctionId> {
        let mut walk = AwaitedCallees {
            planner: self,
            found: Vec::new(),
        };
        walk_hir_block(&mut walk, &f.body);
        walk.found
    }
}

/// The candidates struck because a callee their clone would await gets none, up
/// the chain, each with that callee.
fn struck_by_a_callee(
    candidates: &HashMap<FunctionId, Vec<FunctionId>>,
) -> Vec<(FunctionId, CloneRefusal)> {
    let mut awaited_by: BTreeMap<u32, BTreeSet<u32>> = BTreeMap::new();
    for (caller, callees) in candidates {
        for callee in callees {
            awaited_by.entry(callee.0).or_default().insert(caller.0);
        }
    }
    let without_a_clone: Vec<u32> = awaited_by
        .keys()
        .copied()
        .filter(|&callee| !candidates.contains_key(&FunctionId::new(callee)))
        .collect();
    let struck = dataflow::propagate_traced(without_a_clone, |callee| {
        awaited_by.get(&callee).cloned().unwrap_or_default()
    });
    struck
        .into_iter()
        .filter_map(|(caller, entry)| match entry {
            Entry::Seed => None,
            Entry::From(callee) => Some((
                FunctionId::new(caller),
                CloneRefusal::AwaitsAFunctionWithoutOne(FunctionId::new(callee)),
            )),
        })
        .collect()
}

/// Whether `f`'s body is the source's own, whole, and emitted here.
fn has_a_body_to_copy(f: &HirFunction) -> bool {
    f.is_rewritable_body()
        && !f.is_template_body
        && f.type_params.is_empty()
        && f.link_symbol.is_none()
        && !f.is_program_entry()
}

/// Whether `f`'s body holds a value its scopes release and a machine would have
/// to carry across a wait: an arena allocation, or a captured environment.
fn holds_what_a_wait_would_release(f: &HirFunction) -> bool {
    probes::block_contains_arena_alloc(&f.body) || closure_capture::holds_an_environment(f)
}

struct SpawnedFunctions<'a> {
    program: &'a HirProgram,
    found: Vec<FunctionId>,
}

impl HirVisit for SpawnedFunctions<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Spawn(spawn) = &expr.kind {
            let launched = spawn
                .pooled_call()
                .and_then(|call| self.program.resolve_call_fid(&call.target));
            self.found.extend(launched);
        }
        walk_hir_expr(self, expr);
    }
}

struct AwaitedCallees<'p, 'a> {
    planner: &'p Planner<'a>,
    found: Vec<FunctionId>,
}

impl HirVisit for AwaitedCallees<'_, '_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        let planner = self.planner;
        let wait = planner
            .frames
            .expression_wait(planner.program, planner.traits, expr);
        if let SiteWait::Machine(callee) = wait {
            self.found.push(callee);
        }
        walk_hir_expr_on_frame(self, expr);
    }
}
