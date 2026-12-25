//! Codegen units — how one program is split across several LLVM modules.
//!
//! Entry invariant: a frozen [`HirProgram`] whose functions carry
//! `expanded_size`. Exit invariant: a `Vec<UnitPlan>` partitioning the bodies
//! the build emits, plan 0 owning the binary's shared module state.
//!
//! The cut is at the HIR because LLVM's `Context` is not `Send`: each worker
//! lowers its own module rather than splitting a built one. Every unit declares
//! every signature and defines only its own bodies, so a cross-unit call lowers
//! against a `declare`.

use std::collections::HashSet;
use std::sync::Arc;

use axle_common::limits;
use axle_hir_core::verdict::{InlineHint, Reach};

use axle_hir::program::{HirFunction, HirProgram};

use axle_codegen_llvm_kernel::module::GlobalScope;

/// Which of a program's functions a build emits a body for at all.
#[derive(Debug, Clone)]
pub struct EmittedSet {
    /// One flag per `HirProgram::functions` index.
    emitted: Vec<bool>,
}

impl EmittedSet {
    /// Every declaration carrying an emittable body — before reachability is
    /// asked about.
    pub fn whole_program(hir: &HirProgram) -> Self {
        Self {
            emitted: hir.functions.iter().map(emits_a_body).collect(),
        }
    }

    /// The subset whose LLVM symbol appears in `defined` — the names an
    /// internalised, dead-stripped whole-program module was left with.
    ///
    /// The symbol mapping is `functions::declare`'s (`@link(symbol = …)` when there is
    /// one), so a rename cannot make a live function look dead.
    pub fn from_defined_symbols(hir: &HirProgram, defined: &HashSet<String>) -> Self {
        Self {
            emitted: hir
                .functions
                .iter()
                .map(|f| emits_a_body(f) && defined.contains(f.linked_symbol()))
                .collect(),
        }
    }

    /// Whether the function at `idx` has a body this build emits.
    fn contains(&self, idx: usize) -> bool {
        self.emitted.get(idx).copied().unwrap_or(false)
    }
}

/// What one unit does with one function's body.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum BodyRole {
    /// Another unit emits it; here it is a declaration.
    #[default]
    Absent,
    /// Emitted here and nowhere else, so it keeps `external` linkage.
    Owned,
    /// Emitted in **every** unit with `internal` linkage.
    ///
    /// An inlineable callee has to be a definition in the module that calls it —
    /// a `declare` cannot be inlined, and an inliner runs at every level from
    /// `-O1` (the `always-inline` pass and the cost model). Replicating keeps a
    /// split build's generated code the same shape as a whole-program build's;
    /// the copies are small by construction and the inliner deletes the unused
    /// ones.
    Replicated,
}

/// Which function bodies a module emits. [`Self::All`] stays distinct from a
/// one-unit selection so a single-module build takes the path it always took.
#[derive(Debug, Clone, Default)]
pub enum BodySelection {
    /// Every function with an emittable body, all owned.
    #[default]
    All,
    /// One role per `HirProgram::functions` index. Behind an [`Arc`] because
    /// plans are shared with worker threads and never mutated after planning.
    Selected(Arc<[BodyRole]>),
}

impl BodySelection {
    /// What this unit does with the function at `idx`. An index past the end
    /// answers [`BodyRole::Absent`]: a body no unit emits fails loudly at link,
    /// while a body two units own is a duplicate symbol.
    pub fn role(&self, idx: usize) -> BodyRole {
        match self {
            BodySelection::All => BodyRole::Owned,
            BodySelection::Selected(roles) => roles.get(idx).copied().unwrap_or(BodyRole::Absent),
        }
    }

    /// Whether this unit emits the body at `idx` at all.
    pub fn emits(&self, idx: usize) -> bool {
        self.role(idx) != BodyRole::Absent
    }
}

/// One codegen unit: the bodies it emits, and its relation to the module-scope
/// state the whole binary shares.
#[derive(Debug, Clone, Default)]
pub struct UnitPlan {
    /// The bodies this unit is responsible for.
    pub bodies: BodySelection,
    /// Where the binary's arena cursor and hash key live, seen from this
    /// module. [`GlobalScope::Module`] — the default — is the single-module
    /// answer.
    pub shared_state: GlobalScope,
}

impl UnitPlan {
    /// The plan a single-module build uses: every body, module-private state.
    pub fn whole_program() -> Self {
        Self::default()
    }

    /// Whether this plan is the whole program in one module — what every
    /// non-binary emit path and a `--codegen-units=1` build use.
    pub fn is_whole_program(&self) -> bool {
        matches!(self.bodies, BodySelection::All)
    }
}

/// Split `hir` across `count` codegen units: each owns a stretch of the program
/// ([`neighbouring_runs`]), weighed by stamped `expanded_size`. Counting bodies
/// instead would let one stretch hold the few heavy ones, and the wall clock is
/// the heaviest unit's.
///
/// The order is the program's own, so one program yields one partition and one
/// binary.
///
/// `count` is bounded here, on the one path every request takes, by
/// [`axle_common::limits::CODEGEN_UNITS_MAX`] and by the number of bodies
/// there are to own: a unit past either has nothing to gain and still pays
/// its stdlib merge, its own `Context`, its thread and its object file — and
/// an unbounded `--codegen-units` would open that many threads at once.
/// A bounded `count <= 1` returns the whole-program plan. Bodies outside
/// `emitted` are defined by no unit.
pub fn plan(hir: &HirProgram, count: usize, emitted: &EmittedSet) -> Vec<UnitPlan> {
    let bodies = ProgramBodies::of(hir, emitted);
    let count = count
        .min(limits::CODEGEN_UNITS_MAX)
        .min(bodies.single_owner.len());
    if count <= 1 {
        return vec![UnitPlan::whole_program()];
    }

    neighbouring_runs(&bodies.single_owner, count)
        .into_iter()
        .enumerate()
        .map(|(unit, run)| UnitPlan {
            bodies: BodySelection::Selected(bodies.roles_owning(run).into()),
            shared_state: shared_state_of(unit),
        })
        .collect()
}

/// Unit 0 owns the binary's shared module state: any unit would do, and fixing
/// it means the owner exists whatever the partition is.
fn shared_state_of(unit: usize) -> GlobalScope {
    match unit {
        0 => GlobalScope::BinaryOwner,
        _ => GlobalScope::BinaryImport,
    }
}

/// A body exactly one unit owns, and what emitting it is expected to cost.
#[derive(Debug, Clone, Copy)]
struct WeightedBody {
    /// Its position in the program's function table.
    index: usize,
    /// Its stamped `expanded_size`.
    weight: u64,
}

/// The emitted bodies of a program, told apart by how many units define them.
struct ProgramBodies {
    /// The role of every body in a unit that owns none of them.
    unowned_roles: Vec<BodyRole>,
    /// The bodies to share out, in program order.
    single_owner: Vec<WeightedBody>,
}

impl ProgramBodies {
    fn of(hir: &HirProgram, emitted: &EmittedSet) -> Self {
        let mut bodies = ProgramBodies {
            unowned_roles: vec![BodyRole::Absent; hir.functions.len()],
            single_owner: Vec::new(),
        };
        for (index, f) in hir.functions.iter().enumerate() {
            match (emitted.contains(index), is_replicated(f)) {
                (false, _) => {}
                (true, true) => bodies.unowned_roles[index] = BodyRole::Replicated,
                (true, false) => bodies.single_owner.push(WeightedBody {
                    index,
                    weight: u64::from(f.expanded_size),
                }),
            }
        }
        bodies
    }

    /// The role of every body in the unit that owns `run`.
    fn roles_owning(&self, run: &[WeightedBody]) -> Vec<BodyRole> {
        let mut roles = self.unowned_roles.clone();
        for body in run {
            roles[body.index] = BodyRole::Owned;
        }
        roles
    }
}

/// `bodies` cut into `count` consecutive runs of comparable weight, none empty when
/// there are at least `count` bodies.
///
/// Neighbours stay together because they tend to use the same things: every unit
/// folds its own copy of each replicated and library body it reaches, so bodies
/// sharing theirs cost one copy where bodies dealt out across the units cost one
/// each.
///
/// A run stops at the body that would carry it further past its share than leaving
/// it out falls short. The share is taken again from what is left, so a body heavier
/// than a whole share does not starve the runs after it.
fn neighbouring_runs(bodies: &[WeightedBody], count: usize) -> Vec<&[WeightedBody]> {
    let mut runs = Vec::with_capacity(count);
    let mut rest = bodies;
    for units_left in (1..=count).rev() {
        let (run, after) = rest.split_at(run_length(rest, units_left));
        runs.push(run);
        rest = after;
    }
    runs
}

/// How many of `bodies` the next of `units_left` runs takes.
fn run_length(bodies: &[WeightedBody], units_left: usize) -> usize {
    // One body at least is left to each run still to come.
    let longest = bodies.len().saturating_sub(units_left - 1);
    if units_left == 1 {
        return longest;
    }

    let weight_left: u64 = bodies.iter().map(|body| body.weight).sum();
    let share = weight_left / units_left as u64;
    let mut taken = 0;
    let mut length = 0;
    for body in &bodies[..longest] {
        let overshoots = 2 * taken + body.weight > 2 * share;
        if length > 0 && overshoots {
            break;
        }
        taken += body.weight;
        length += 1;
    }
    length
}

/// Whether a function is emitted in every unit rather than one.
///
/// A body the inliner may fold must be a definition where it is called: a
/// `declare` cannot be folded, so a body left owned by one unit is a call from
/// every other.
///
/// | Stamp | Replicated |
/// |---|---|
/// | `Always`, `Hint` | yes: sema offered it |
/// | none | up to [`limits::CODEGEN_UNIT_REPLICATE_MAX_STMTS`]: no offer, yet small enough for the cost model |
/// | `Never` | no: it was moved out of its caller or declared cold on purpose |
///
/// An `extern "C"` export and the entry point are never replicated — the binary
/// owes the outside world exactly one of each.
fn is_replicated(f: &HirFunction) -> bool {
    let owed_once = f.c_export || f.is_program_entry();
    match (owed_once, f.inline_hint) {
        (true, _) => false,
        (false, InlineHint::Always | InlineHint::Hint) => true,
        (false, InlineHint::None) => f.expanded_size <= limits::CODEGEN_UNIT_REPLICATE_MAX_STMTS,
        (false, InlineHint::Never) => false,
    }
}

/// Whether a declaration carries an emittable body — the two stamped shapes
/// pass 3 skips.
///
/// The partitioner and pass 3 read the same function, deliberately: a body
/// planned into a unit that then declines to emit it is a symbol no unit
/// defines, and the link fails naming it with nothing to say why.
///
/// A function sema stamped unreached has no body left to emit: it is declared,
/// so a call to it that nothing was supposed to make fails the link by name.
pub(crate) fn emits_a_body(f: &HirFunction) -> bool {
    !f.is_native && !f.is_template_body && f.reach == Reach::Reached
}

/// `true` when sema stamped a function of `hir` unreached, so
/// [`EmittedSet::whole_program`] is the set the program reaches and not every
/// body it carries.
///
/// A program with nothing to drop answers `false` like one sema was not asked
/// to prune: the caller then learns the set from a built module, which is right
/// in both cases.
pub fn reach_is_stamped(hir: &HirProgram) -> bool {
    hir.functions.iter().any(|f| f.reach == Reach::Unreached)
}

/// How many codegen units a program of `total_weight` should use on a machine
/// offering `parallelism` threads.
///
/// One unit below [`axle_common::limits::CODEGEN_UNIT_MIN_WEIGHT`], since every
/// extra unit re-merges the stdlib bitcode into its own module. Above it, one
/// unit per that weight, capped by `parallelism` (more units than threads add
/// fixed cost and no throughput) and by
/// [`axle_common::limits::CODEGEN_UNITS_MAX`].
pub fn unit_count_for(total_weight: u64, parallelism: usize) -> usize {
    let min_weight = limits::CODEGEN_UNIT_MIN_WEIGHT;
    if total_weight < min_weight {
        return 1;
    }
    let by_size = usize::try_from(total_weight / min_weight).unwrap_or(usize::MAX);
    let ceiling = parallelism.clamp(1, limits::CODEGEN_UNITS_MAX);
    by_size.clamp(1, ceiling)
}

/// The program's total emitted weight, the input to [`unit_count_for`].
pub fn total_weight(hir: &HirProgram, emitted: &EmittedSet) -> u64 {
    hir.functions
        .iter()
        .enumerate()
        .filter(|(i, _)| emitted.contains(*i))
        .map(|(_, f)| u64::from(f.expanded_size))
        .sum()
}

#[cfg(test)]
mod tests {
    use axle_common::limits::{CODEGEN_UNITS_MAX, CODEGEN_UNIT_MIN_WEIGHT};
    use axle_diagnostics::Span;

    use super::*;

    /// Functions weighing `weights`, each kept out of line so that the weight
    /// alone decides the partition; a test about replication sets the hint.
    fn program_with_weights(weights: &[u32]) -> HirProgram {
        let mut p = HirProgram::default();
        for (i, w) in weights.iter().enumerate() {
            let mut f = HirFunction::placeholder(format!("f{i}"), Span::dummy());
            f.expanded_size = *w;
            f.inline_hint = InlineHint::Never;
            p.functions.push(f);
        }
        p
    }

    /// One function stamped unreached is what tells a split it can be planned
    /// from the HIR; a program sema dropped nothing from must answer `false`,
    /// or the split would take every body it carries for a reached one.
    #[test]
    fn test_reach_is_stamped_only_when_a_function_is_unreached() {
        let mut hir = program_with_weights(&[10, 20]);
        assert!(!reach_is_stamped(&hir));

        hir.functions[1].set_reach(Reach::Unreached);
        assert!(reach_is_stamped(&hir));
    }

    /// The set a split is planned from leaves out what sema stamped unreached:
    /// a unit claiming such a function would define a symbol with no body.
    #[test]
    fn test_whole_program_set_leaves_out_an_unreached_function() {
        let mut hir = program_with_weights(&[10, 20, 30]);
        hir.functions[1].set_reach(Reach::Unreached);

        let emitted = EmittedSet::whole_program(&hir);
        let plans = plan(&hir, 2, &emitted);
        assert_eq!(plans.len(), 2);
        assert!(plans.iter().all(|p| !p.bodies.emits(1)));
        assert_eq!(plans.iter().filter(|p| p.bodies.emits(0)).count(), 1);
    }

    /// A count of 1 (or 0) must hand back the whole-program plan — the shape
    /// that takes the pre-units code path. A `Selected` plan covering every
    /// function would be behaviourally equal and structurally different, and
    /// the difference is exactly what the single-unit guarantee rests on.
    #[test]
    fn test_plan_single_unit_is_the_whole_program_plan() {
        let hir = program_with_weights(&[10, 20, 30]);
        let emitted = EmittedSet::whole_program(&hir);
        let plans = plan(&hir, 1, &emitted);
        assert_eq!(plans.len(), 1);
        assert!(plans[0].is_whole_program());
        assert_eq!(plans[0].shared_state, GlobalScope::Module);
    }

    /// Every emittable body must be claimed by exactly one unit. A body claimed
    /// twice is a duplicate-symbol link failure; a body claimed by none is an
    /// undefined symbol — the partition property is the whole correctness
    /// argument, so it is asserted directly.
    #[test]
    fn test_plan_every_body_is_claimed_exactly_once() {
        let hir = program_with_weights(&[500, 3, 7, 900, 1, 42, 42, 8]);
        let emitted = EmittedSet::whole_program(&hir);
        let plans = plan(&hir, 3, &emitted);
        for idx in 0..hir.functions.len() {
            let claims = plans.iter().filter(|p| p.bodies.emits(idx)).count();
            assert_eq!(claims, 1, "function {idx} claimed by {claims} units");
        }
    }

    /// The two heaviest functions must land in different units. This is the
    /// property round-robin loses and the reason the partitioner weighs at all:
    /// with both giants in one unit the split buys nothing.
    #[test]
    fn test_plan_two_dominant_functions_land_in_different_units() {
        let hir = program_with_weights(&[21_000, 20_500, 300, 200, 100, 50]);
        let emitted = EmittedSet::whole_program(&hir);
        let plans = plan(&hir, 4, &emitted);
        let unit_of = |idx: usize| plans.iter().position(|p| p.bodies.emits(idx));
        assert_ne!(
            unit_of(0),
            unit_of(1),
            "the two dominant functions must not share a unit"
        );
    }

    /// The same program must always produce the same partition — a build whose
    /// object files depend on iteration order is a build whose binary does.
    #[test]
    fn test_plan_is_deterministic_across_runs() {
        let hir = program_with_weights(&[5, 5, 5, 5, 900, 5, 5, 12, 12, 12]);
        let emitted = EmittedSet::whole_program(&hir);
        let first = plan(&hir, 3, &emitted);
        for _ in 0..8 {
            let again = plan(&hir, 3, &emitted);
            for (a, b) in first.iter().zip(&again) {
                for idx in 0..hir.functions.len() {
                    assert_eq!(a.bodies.emits(idx), b.bodies.emits(idx));
                }
            }
        }
    }

    /// Exactly one unit owns the shared module state, and it is unit 0. Two
    /// owners duplicate the arena cursor; none leaves it undefined at link.
    #[test]
    fn test_plan_exactly_one_unit_owns_the_shared_state() {
        let hir = program_with_weights(&[10; 12]);
        let emitted = EmittedSet::whole_program(&hir);
        let plans = plan(&hir, 4, &emitted);
        let owners = plans
            .iter()
            .filter(|p| p.shared_state == GlobalScope::BinaryOwner)
            .count();
        assert_eq!(owners, 1, "the binary must have exactly one state owner");
        assert_eq!(plans[0].shared_state, GlobalScope::BinaryOwner);
    }

    /// A native declaration and a template body carry no emitted body, so no
    /// unit may claim them — charging one a unit's weight would skew the
    /// partition by work that is never done.
    #[test]
    fn test_plan_skips_bodies_no_unit_emits() {
        // Two emittable bodies, so a two-unit request is not lowered to the
        // whole-program plan (which answers `Owned` for every index and skips
        // the bodiless ones at emission instead).
        let mut hir = program_with_weights(&[100, 100, 100, 100]);
        hir.functions[2].is_native = true;
        hir.functions[3].is_template_body = true;
        let emitted = EmittedSet::whole_program(&hir);
        let plans = plan(&hir, 2, &emitted);
        assert_eq!(plans.len(), 2);
        assert!(plans.iter().all(|p| !p.bodies.emits(2)));
        assert!(plans.iter().all(|p| !p.bodies.emits(3)));
        assert_eq!(plans.iter().filter(|p| p.bodies.emits(0)).count(), 1);
        assert_eq!(plans.iter().filter(|p| p.bodies.emits(1)).count(), 1);
    }

    /// A program below the weight floor stays at one unit whatever the machine
    /// offers: splitting it would pay the per-unit stdlib merge for a backend
    /// that was never the bottleneck.
    #[test]
    fn test_unit_count_for_small_program_stays_at_one() {
        assert_eq!(unit_count_for(0, 32), 1);
        assert_eq!(unit_count_for(CODEGEN_UNIT_MIN_WEIGHT - 1, 32), 1);
    }

    /// Above the floor the count follows the work, and is capped by the
    /// machine's parallelism — units past the thread count add fixed cost and
    /// no throughput.
    #[test]
    fn test_unit_count_for_is_capped_by_parallelism_and_by_the_hard_cap() {
        assert_eq!(unit_count_for(CODEGEN_UNIT_MIN_WEIGHT * 8, 2), 2);
        assert_eq!(unit_count_for(CODEGEN_UNIT_MIN_WEIGHT * 4, 32), 4);
        assert_eq!(
            unit_count_for(CODEGEN_UNIT_MIN_WEIGHT * 10_000, 4096),
            CODEGEN_UNITS_MAX
        );
    }

    /// A single thread must never be asked for zero units — the caller divides
    /// by this and a zero would be a build that emits nothing. Zero
    /// parallelism is what `available_parallelism` failing reports, and a
    /// weight of zero is an empty program: both are answered with one unit.
    #[test]
    fn test_unit_count_for_never_returns_zero() {
        assert_eq!(unit_count_for(u64::MAX, 0), 1);
        assert_eq!(unit_count_for(0, 0), 1);
        assert_eq!(unit_count_for(0, 64), 1);
    }

    /// An `Always` body is defined in every unit and owned by none: a `declare`
    /// cannot be inlined, and an inliner runs at every level from `-O1`. The two
    /// exclusions — a C export and the entry
    /// point — are owed to the outside world exactly once and stay owned.
    #[test]
    fn test_plan_replicated_body_is_claimed_by_every_unit() {
        let mut hir = program_with_weights(&[500, 20, 300, 40]);
        hir.functions[1].inline_hint = InlineHint::Always;
        hir.functions[3].inline_hint = InlineHint::Always;
        hir.functions[3].c_export = true;
        let emitted = EmittedSet::whole_program(&hir);
        let plans = plan(&hir, 3, &emitted);
        assert_eq!(plans.len(), 3);
        for p in &plans {
            assert_eq!(p.bodies.role(1), BodyRole::Replicated);
        }
        assert_eq!(plans.iter().filter(|p| p.bodies.emits(3)).count(), 1);
        assert!(plans
            .iter()
            .all(|p| p.bodies.role(3) != BodyRole::Replicated));
        for idx in [0usize, 2] {
            assert_eq!(plans.iter().filter(|p| p.bodies.emits(idx)).count(), 1);
        }
    }

    /// A `Hint` body is the one sema judged worth folding wherever it is called,
    /// so another unit holding only a `declare` of it can never fold it: it is
    /// defined in every unit like an `Always` one. A body with no hint, or kept
    /// out of line, is a body nobody asked to fold and stays owned by one unit.
    #[test]
    fn test_plan_hint_body_is_defined_in_every_unit_and_an_unhinted_one_is_owned() {
        let mut hir = program_with_weights(&[500, 20, 300, 40]);
        hir.functions[1].inline_hint = InlineHint::Hint;
        hir.functions[2].inline_hint = InlineHint::None;
        hir.functions[3].inline_hint = InlineHint::Never;
        let emitted = EmittedSet::whole_program(&hir);
        let plans = plan(&hir, 3, &emitted);
        for p in &plans {
            assert_eq!(p.bodies.role(1), BodyRole::Replicated);
        }
        for idx in [0usize, 2, 3] {
            assert_eq!(plans.iter().filter(|p| p.bodies.emits(idx)).count(), 1);
        }
    }

    /// A body with no stamp is the one the cost model may still fold at a hot
    /// call site, so it is defined in every unit up to the ceiling and owned by
    /// one past it. One kept out of line on purpose, or exported to C, stays
    /// owned whatever it weighs.
    #[test]
    fn test_plan_unstamped_body_is_defined_everywhere_up_to_the_ceiling() {
        let ceiling = limits::CODEGEN_UNIT_REPLICATE_MAX_STMTS;
        let mut hir = program_with_weights(&[500, ceiling, ceiling + 1, 3, 2, 800]);
        for idx in [1, 2, 4] {
            hir.functions[idx].inline_hint = InlineHint::None;
        }
        hir.functions[4].c_export = true;
        let emitted = EmittedSet::whole_program(&hir);
        let plans = plan(&hir, 3, &emitted);
        assert_eq!(plans.len(), 3);

        let in_every_unit = |idx| {
            plans
                .iter()
                .all(|p| p.bodies.role(idx) == BodyRole::Replicated)
        };
        let in_one_unit = |idx| {
            plans
                .iter()
                .filter(|p| p.bodies.role(idx) == BodyRole::Owned)
                .count()
                == 1
        };
        assert!(in_every_unit(1), "at the ceiling");
        assert!(in_one_unit(2), "one past the ceiling");
        assert!(in_one_unit(3), "kept out of line");
        assert!(in_one_unit(4), "an export");
    }

    /// An explicit count is a request, not a command: the ceiling and the
    /// number of bodies both bound it. Past the ceiling every unit still pays
    /// its stdlib merge and its object file; past the body count a unit has
    /// nothing to emit and pays them for an empty module.
    #[test]
    fn test_plan_clamps_an_explicit_count_to_the_ceiling_and_the_body_count() {
        let many = vec![100u32; CODEGEN_UNITS_MAX * 4];
        let hir = program_with_weights(&many);
        let emitted = EmittedSet::whole_program(&hir);
        assert_eq!(plan(&hir, 100_000, &emitted).len(), CODEGEN_UNITS_MAX);

        let few = program_with_weights(&[10, 20, 30]);
        let emitted = EmittedSet::whole_program(&few);
        assert_eq!(plan(&few, CODEGEN_UNITS_MAX, &emitted).len(), 3);

        let one = program_with_weights(&[10]);
        let emitted = EmittedSet::whole_program(&one);
        let plans = plan(&one, 4, &emitted);
        assert_eq!(plans.len(), 1);
        assert!(plans[0].is_whole_program());
    }

    /// The weight of each run, and the bodies each holds, for a cut of `weights`.
    fn cut(weights: &[u64], count: usize) -> Vec<Vec<u64>> {
        let bodies: Vec<WeightedBody> = weights
            .iter()
            .enumerate()
            .map(|(index, &weight)| WeightedBody { index, weight })
            .collect();
        neighbouring_runs(&bodies, count)
            .into_iter()
            .map(|run| run.iter().map(|body| body.weight).collect())
            .collect()
    }

    /// Bodies declared side by side stay side by side: a run is a stretch of the
    /// program, never a selection from it.
    #[test]
    fn test_neighbouring_runs_keep_the_program_order() {
        assert_eq!(cut(&[1, 2, 3, 3, 2, 1], 2), [vec![1, 2, 3], vec![3, 2, 1]]);
    }

    /// A body whose middle falls just past the share is left to the next run, an odd
    /// weight included.
    #[test]
    fn test_neighbouring_runs_weigh_an_odd_body_exactly() {
        assert_eq!(cut(&[4, 3, 3], 2), [vec![4], vec![3, 3]]);
    }

    /// A body heavier than a fair share takes a run of its own wherever it stands,
    /// and the rest is shared again without it.
    #[test]
    fn test_neighbouring_runs_give_a_dominant_body_a_run_of_its_own() {
        assert_eq!(cut(&[900, 5, 5, 5, 5], 3)[0], [900]);
        assert_eq!(cut(&[5, 5, 900, 5, 5], 3)[1], [900]);
        assert_eq!(cut(&[5, 5, 5, 5, 900], 3)[2], [900]);
    }

    /// Every run holds a body, weightless ones included: a unit with nothing to emit
    /// would pay its fixed cost for an empty object.
    #[test]
    fn test_neighbouring_runs_leave_no_run_empty() {
        for weights in [[0, 0, 0, 0], [1, 1, 1, 1000], [1000, 0, 0, 0]] {
            for count in 1..=weights.len() {
                let runs = cut(&weights, count);
                assert_eq!(runs.len(), count);
                assert!(
                    runs.iter().all(|run| !run.is_empty()),
                    "{weights:?} in {count}"
                );
                assert_eq!(runs.concat(), weights);
            }
        }
    }
}
