//! The relational pass entry — the phase sequence from program-wide inputs to the
//! stamped elisions.
//!
//! **Entry**: a program that `range`, `bounds_dom` and `bounds_redundancy` have
//! already run over, so only a still-`Checked` access is upgraded.
//!
//! **Exit**: `BoundsCheckPolicy::Elided` stamped on every relationally proven
//! access, the width witness on the casts it justifies, and the two bridge
//! tables the later passes read (`discharged_faults`, `call_interface_facts`)
//! published on the program. An un-run pass leaves every guard `Checked`.
//!
//! The phases, in order: build the [`RelationalInputs`]; build every eligible
//! function's CFG once from a **clone** of its body; solve the whole-program tier;
//! fold each outcome into [`Findings`]; solve the container internals alone; stamp.

use std::collections::{HashMap, HashSet};
use std::mem;

use axle_hir_core::ids::{FunctionId, TypeId};

use axle_hir::program::HirProgram;

use super::container::grow::{grow_helpers, GrowHelper};
use super::dataflow::call_site_verdicts::CallSiteVerdicts;
use super::dataflow::harvest::Harvest;
use super::dataflow::read_solved::{solve, SolveOutcome};
use super::dataflow::units::{Tier, UnitSources};
use super::dataflow::width_stamp;
use super::graph::field_barrier::WriteFacts;
use super::graph::parking_callees::ParkingCallees;
use super::interproc::call_world::CallWorld;
use super::interproc::sealed_callees::{RecordedCallers, SealedCallees};
use super::interproc::size_ctx::SizeCtx;
use super::interproc::size_effect::{size_effects, SizeEffects};
use super::interproc::whole_program::{SolveContext, Unit, UnitState};
use super::invariant::class_invariant::publish_class_invariants;
use super::invariant::{HelperPreconditions, InvEdge};
use super::methods::MethodTable;
use super::trace;

/// What every phase reads about the program as a whole, derived from it once.
///
/// The size-recognition context ([`Self::size_ctx`]) is built from these on
/// demand rather than stored beside them: it borrows `effects` and `table`, and a
/// struct holding both a value and a borrow of it cannot be moved.
pub(super) struct RelationalInputs {
    /// Capacity-setting helpers, so the capacity transfer resolves a
    /// `self.__growTo(...)` call site.
    helpers: HashMap<FunctionId, GrowHelper>,
    /// Method resolution without re-borrowing the program the stamping walk holds
    /// mutably.
    table: MethodTable,
    /// The verified per-class field invariants (`keys.length == cap`,
    /// `mask == cap - 1`, `cap >= 1`, `len <= cap`, …), seeded into each method of
    /// the class so a field-rooted access can elide.
    invariants: HashMap<TypeId, Vec<InvEdge>>,
    helper_preconditions: HelperPreconditions,
    effects: SizeEffects,
    /// The functions summarised as writing nothing in their callers' memory,
    /// lifted out of the program so the units can hold them: the units outlive
    /// the mutable stamping walk, and a borrow of `program.functions` would keep
    /// the program shared while it is stamped. Read through [`WriteFacts`] to
    /// lift a field barrier a call no longer justifies.
    writes_nothing: HashSet<FunctionId>,
    /// The functions a call to which may park the task, lifted for the same
    /// reason; a call to one is a field barrier whatever it was handed.
    parking: ParkingCallees,
    /// Whether the direct calls are all the calls of the program.
    world: CallWorld,
}

impl RelationalInputs {
    /// Derive the inputs, publishing the verified class invariants on `program` on
    /// the way.
    pub(super) fn of(program: &mut HirProgram) -> Self {
        let helpers = grow_helpers(program);
        let table = MethodTable::build(program);
        let (invariants, helper_preconditions) =
            publish_class_invariants(program, &helpers, &table);
        let effects = size_effects(program);
        // Owned copy: the units must not borrow `program` (they are re-solved while
        // `program` is stamped mutably), exactly as `effects` and `table` are lifted
        // rather than borrowed.
        let writes_nothing = program.functions_writing_nothing();
        let parking = ParkingCallees::of(program);
        Self {
            helpers,
            table,
            invariants,
            helper_preconditions,
            effects,
            writes_nothing,
            parking,
            world: CallWorld::of(program),
        }
    }

    /// The interprocedural `ContainerSize` recognition context. It reads
    /// `program` only while it is built, so the units made from it outlive the
    /// mutable stamping walk.
    pub(super) fn size_ctx(&self, program: &HirProgram) -> SizeCtx<'_> {
        SizeCtx::build(program, &self.effects, &self.table)
    }

    /// Every eligible function's CFG, built once from a clone of its body: the
    /// whole-program fixpoint re-solves these many times, and stamping then walks
    /// the real body against the same graph (Stamp mode re-walks identical HIR and
    /// touches no payload, so the access numbering matches).
    pub(super) fn units<'a>(
        &'a self,
        program: &HirProgram,
        size_ctx: &'a SizeCtx<'a>,
        tier: Tier,
    ) -> Vec<Unit<'a>> {
        let sources = UnitSources {
            size_ctx,
            invariants: &self.invariants,
            helper_preconditions: &self.helper_preconditions,
            write_facts: WriteFacts::new(&self.table, &self.writes_nothing, &self.parking),
            harvest: Harvest::of(tier, self.world),
        };
        sources.units(program, tier)
    }

    /// What every solve of a unit reads besides the unit.
    fn solve_context(&self) -> SolveContext<'_> {
        SolveContext {
            helpers: &self.helpers,
            table: &self.table,
        }
    }

    /// The whole-program states, or `None` in an open world.
    ///
    /// An entry precondition is discharged over the call sites this analysis
    /// *recorded*, so it is concluded only for a function [`SealedCallees`]
    /// seals: one whose every caller is a unit of this solve. A trait-dispatched or
    /// indirect call anywhere opens the world — loop invariants would survive the
    /// weaker gate, but they are mutually inductive with the preconditions, so the
    /// whole tier stands or falls together and the open world takes the per-unit
    /// solve instead.
    pub(super) fn whole_program_states(
        &self,
        program: &HirProgram,
        units: &mut [Unit],
    ) -> Option<(Vec<UnitState>, usize)> {
        let recorded: HashSet<FunctionId> = units.iter().map(|unit| unit.fid).collect();
        let sealed = SealedCallees::build(
            program,
            self.world,
            &self.table,
            RecordedCallers::Only(&recorded),
        );
        if !sealed.is_first_order() {
            trace::wp_open_world();
            return None;
        }
        Some(self.solve_context().refine(units, &sealed))
    }

    /// The whole-program greatest fixpoint — loop invariants and entry
    /// preconditions verified together, since either can rest on the other — read
    /// back as one outcome per unit. With nothing proposed, or nothing surviving,
    /// it degrades exactly to the ordinary per-function solve.
    ///
    /// In an open world no candidate is ever proposed and the fixpoint is the plain
    /// per-function solve, whose states only their own unit reads: each is
    /// harvested as soon as it is solved, so the units' states never all coexist.
    fn solve_whole_program(&self, program: &HirProgram, units: &mut [Unit]) -> Vec<SolveOutcome> {
        match self.whole_program_states(program, units) {
            Some((states, _candidates_verified)) => units
                .iter()
                .zip(&states)
                .map(|(unit, state)| solve(unit, state))
                .collect(),
            None => self
                .solve_context()
                .solve_each_alone(units, solve)
                .unwrap_or_else(|| units.iter().map(|unit| solve(unit, &None)).collect()),
        }
    }

    /// The container internals, solved alone under no assumption: a body
    /// reconstructed from a precompiled generic body takes no part in the
    /// whole-program tier (see [`Tier`]).
    fn solve_local(&self, units: &mut [Unit]) -> Vec<HashSet<usize>> {
        self.solve_context()
            .solve_each_alone(units, |unit, state| solve(unit, state).elide)
            .unwrap_or_else(|| units.iter().map(|unit| solve(unit, &None).elide).collect())
    }
}

/// What the solves concluded, accumulated across both tiers until it is
/// published and stamped.
#[derive(Default)]
struct Findings {
    /// Every visit of every call node, folded so a node keeps only what all
    /// of its visits prove.
    call_sites: CallSiteVerdicts,
    /// Per function, the access sequence numbers whose bounds check is elided.
    elisions: HashMap<FunctionId, HashSet<usize>>,
}

impl Findings {
    /// Fold one whole-program unit's outcome into the tables the consumers read.
    fn absorb(&mut self, function: FunctionId, outcome: SolveOutcome) {
        self.call_sites.absorb(outcome.call_sites);
        self.record_elisions(function, outcome.elide);
    }

    fn record_elisions(&mut self, function: FunctionId, elide: HashSet<usize>) {
        if !elide.is_empty() {
            self.elisions.insert(function, elide);
        }
    }

    /// Publish the bridge tables, and the width witness that rides the same
    /// discharges — see [`width_stamp`]'s `//!` for the premise chain and why
    /// it adds none the elision does not already carry.
    ///
    /// `call_interface_facts` is what each caller proves about its actuals, over
    /// the callee's canonical interface keys; the interprocedural tier reads it and
    /// therefore never re-runs the forward dataflow.
    fn publish(&mut self, program: &mut HirProgram) {
        let call_sites = mem::take(&mut self.call_sites);
        width_stamp::stamp(program, &call_sites.width_fit());
        program.set_discharged_faults(call_sites.discharged());
        program.set_call_interface_facts(call_sites.interface_facts());
    }

    /// Stamp the elisions — the only mutable walk, and the only place the real
    /// body is touched.
    fn stamp<'a>(
        &mut self,
        program: &mut HirProgram,
        units: &mut [Unit<'a>],
        local: &mut [Unit<'a>],
    ) {
        if self.elisions.is_empty() {
            return;
        }
        let mut by_function: HashMap<FunctionId, &mut Unit<'a>> = units
            .iter_mut()
            .chain(local.iter_mut())
            .map(|unit| (unit.fid, unit))
            .collect();
        for f in program.iter_user_functions_mut() {
            let (Some(elide), Some(unit)) =
                (self.elisions.remove(&f.id), by_function.get_mut(&f.id))
            else {
                continue;
            };
            unit.scan.begin_stamp(elide);
            unit.scan.walk(&mut f.body);
        }
    }
}

/// Stamp `BoundsCheckPolicy::Elided` on every relationally-proven index access
/// across the program's user functions. Skips native / machine / carried-template
/// bodies (mirrors `range` / `bounds_dom`).
pub(crate) fn run(program: &mut HirProgram) {
    let inputs = RelationalInputs::of(program);
    let size_ctx = inputs.size_ctx(program);

    let mut units = inputs.units(program, &size_ctx, Tier::WholeProgram);
    let outcomes = inputs.solve_whole_program(program, &mut units);
    let mut findings = Findings::default();
    for (unit, outcome) in units.iter().zip(outcomes) {
        findings.absorb(unit.fid, outcome);
    }
    findings.publish(program);

    let mut local = inputs.units(program, &size_ctx, Tier::Local);
    let local_elisions = inputs.solve_local(&mut local);
    for (unit, elide) in local.iter().zip(local_elisions) {
        findings.record_elisions(unit.fid, elide);
    }

    findings.stamp(program, &mut units, &mut local);
}
