//! Which functions get a machine clone, and the id each clone takes.
//!
//! A function is cloned when a `spawn` runs it or a clone awaits it, when its
//! frame form is `Machine`, and when every free function it awaits through a
//! call is cloned too: a clone whose callee has none would have no machine to
//! await. That last condition is a greatest fixpoint, settled by striking
//! candidates until none is struck.
//!
//! # Which way "conservative" runs
//!
//! A function this plan declines keeps its stack: memory, never correctness.
//! Declined beside a frame form other than `Machine`:
//!
//! - anything but a free function whose body is the source's own and is
//!   emitted here (a method has no slot for a second body; a native, a carried
//!   or a template body, or a body bound to another symbol, has none to copy;
//!   the entry point is never a machine);
//! - a body holding an `async { }` block, an arena allocation or a function
//!   value that may carry an environment, whose `async fn` rules a plain body
//!   never had to meet;
//! - a body that may release an object whose destructor lets another task run
//!   ([`WaitingTeardowns`]): this stage precedes the teardowns that would call
//!   it, so the frame form cannot see them yet.
//!
//! Entry: the built HIR and its suspension fact. Exit: the plan; the program
//! is unchanged.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use axle_hir_core::ids::FunctionId;
use axle_hir_core::verdict::FrameForm;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::query::probes;
use axle_hir::query::Probe;
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};

use axle_sema_facts::call::from_hir::TraitPolicy;
use axle_sema_facts::call::suspending::{self, CallWait, SuspendingFrames};
use axle_sema_kernel::graph::cfg::CfgError;

use crate::hir_checks::closure_capture;

use super::waiting_teardowns::WaitingTeardowns;

/// The functions to clone, each with the id its clone takes.
pub(super) struct ClonePlan {
    /// Natural function → its clone. Ordered by the natural id, which is the
    /// order the clones are appended in, so the ids follow the table.
    clone_of: BTreeMap<FunctionId, FunctionId>,
}

impl ClonePlan {
    /// The plan for `program`.
    pub(super) fn of(
        program: &HirProgram,
        frames: &SuspendingFrames,
        traits: TraitPolicy<'_>,
    ) -> Result<ClonePlan, CfgError> {
        let planner = Planner {
            program,
            frames,
            traits,
            teardowns: WaitingTeardowns::of(program, frames, traits)?,
        };
        let cloned = planner.closed_over_awaits(planner.reached_from_spawns());
        let first = program.functions.len();
        let clone_of = cloned
            .into_iter()
            .enumerate()
            .filter_map(|(k, natural)| {
                let id = u32::try_from(first + k).ok()?;
                Some((natural, FunctionId::new(id)))
            })
            .collect();
        Ok(ClonePlan { clone_of })
    }

    /// Whether the plan clones nothing.
    pub(super) fn is_empty(&self) -> bool {
        self.clone_of.is_empty()
    }

    /// The clone of `natural`, when the plan cuts one.
    pub(super) fn clone_of(&self, natural: FunctionId) -> Option<FunctionId> {
        self.clone_of.get(&natural).copied()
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
    /// The eligible functions a pooled `spawn` runs, and every eligible
    /// function their clones would await, each with the callees it awaits.
    fn reached_from_spawns(&self) -> HashMap<FunctionId, Vec<FunctionId>> {
        let mut reached: HashMap<FunctionId, Vec<FunctionId>> = HashMap::new();
        let mut pending: Vec<FunctionId> = self.spawned_functions();
        while let Some(fid) = pending.pop() {
            if reached.contains_key(&fid) {
                continue;
            }
            let Some(f) = self.eligible(fid) else {
                continue;
            };
            let callees = self.awaited_callees(f);
            pending.extend(callees.iter().copied());
            reached.insert(fid, callees);
        }
        reached
    }

    /// Strike every candidate that awaits a callee without a clone, until none
    /// is struck: what is left can all be cut.
    fn closed_over_awaits(
        &self,
        reached: HashMap<FunctionId, Vec<FunctionId>>,
    ) -> BTreeSet<FunctionId> {
        let mut candidates: BTreeSet<FunctionId> = reached.keys().copied().collect();
        loop {
            let struck: Vec<FunctionId> = candidates
                .iter()
                .copied()
                .filter(|fid| {
                    reached
                        .get(fid)
                        .is_some_and(|callees| callees.iter().any(|g| !candidates.contains(g)))
                })
                .collect();
            if struck.is_empty() {
                return candidates;
            }
            for fid in struck {
                candidates.remove(&fid);
            }
        }
    }

    /// The function `fid`, when it may have a clone at all, before its callees
    /// are asked.
    fn eligible(&self, fid: FunctionId) -> Option<&HirFunction> {
        let f = self.program.try_function(fid)?;
        let own_body = f.is_rewritable_body()
            && !f.is_template_body
            && f.type_params.is_empty()
            && f.link_symbol.is_none();
        let cuttable = suspending::owns_a_machine(self.program, f)
            && own_body
            && !f.is_program_entry()
            && self.frames.frame_form(fid) == FrameForm::Machine
            && !self.teardowns.may_run_in(fid)
            && !self.holds_what_only_an_async_fn_refuses(f);
        cuttable.then_some(f)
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

    /// Whether `f`'s body holds what an `async fn` is refused for and a plain
    /// body is not.
    fn holds_what_only_an_async_fn_refuses(&self, f: &HirFunction) -> bool {
        let async_block = f
            .body
            .any_expr(|expr| Probe::found_when(matches!(expr.kind, HirExprKind::AsyncBlock(_))));
        async_block
            || probes::block_contains_arena_alloc(&f.body)
            || closure_capture::refuses_as_async(self.program, f)
    }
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
        if let HirExprKind::Spawn(spawn) = &expr.kind {
            for arg in spawn.launch_args() {
                self.visit_expr(arg);
            }
            return;
        }
        let planner = self.planner;
        let wait = planner
            .frames
            .call_wait(planner.program, planner.traits, expr);
        if let CallWait::Machine(callee) = wait {
            self.found.push(callee);
        }
        walk_hir_expr(self, expr);
    }
}
