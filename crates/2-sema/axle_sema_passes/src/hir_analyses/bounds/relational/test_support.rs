//! Probes the sema tests read the relational pass through.
//!
//! Each runs part of the pass on a program and answers one question about what it
//! concluded, so a test can say *which* tier failed rather than only that an
//! elision did not happen.

use axle_common::limits;
use axle_hir_core::ids::{HirNodeId, ParamId};
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::verdict::HirFunctionKind;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::HirProgram;
use axle_hir::query::indices::TypeIndices;
use axle_hir::stmt::HirBlock;
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};

use axle_sema_kernel::dataflow::lattice::Lifted;
use axle_sema_kernel::relational::{query_diff, tighten, Dbc, DiffKey};

use super::container::grow::{grow_helpers, node_grow_keys};
use super::dataflow::flow::{node_kills, run_dataflow, SolveEdges};
use super::dataflow::nonneg::{proven_nonneg_locals, NonnegPremise};
use super::dataflow::units::Tier;
use super::domain::terms::{Place, Term};
use super::fault::interproc_fault::entry_facts;
use super::graph::cfg::Cfg;
use super::interproc::interface;
use super::interproc::size_ctx::SizeCtx;
use super::interproc::size_effect::size_effects;
use super::invariant::class_invariants;
use super::invariant::consume::nonneg_edges;
use super::invariant::invariant_solve::{ConstructorSolves, ExitVerdict, SolveTables, SolvedBody};
use super::invariant::InvEdge;
use super::methods::MethodTable;
use super::run::{run, RelationalInputs};

/// Does `fn_name`'s **interprocedural entry fact** prove
/// `Param(size_param) <= ContainerSize(Param(recv_param))`?
///
/// Runs the harvest (`run` fills `call_interface_facts`, which the production
/// consumer reads in place) so a test can inspect what every caller guarantees.
/// Reading the relation through a query, rather than a bespoke accessor, is the
/// same thing the production consumer does.
pub(crate) fn entry_fact_proves_size_bound(
    program: &mut HirProgram,
    fn_name: &str,
    size_param: u32,
    recv_param: u32,
) -> bool {
    run(program);
    let facts = entry_facts(program);
    let Some(f) = find_function(program, fn_name) else {
        return false;
    };
    let (Some(hi), Some(lo)) = (
        interface::canonical_key(Term::Param(ParamId::new(size_param))),
        interface::canonical_key(Term::ContainerSize(Place::Param(ParamId::new(recv_param)))),
    ) else {
        return false;
    };
    facts
        .get(&f.id)
        .is_some_and(|d| query_diff(d, hi, lo, limits::REL_MAX_HOPS) <= 0)
}

/// Does some call inside `fn_name` carry, in the state its caller reached it
/// with, the **strict** floor `0 < ContainerSize(Param(0))` — the receiver of the
/// call is provably non-empty?
///
/// Reads `call_interface_facts` after `run`, so it sees the converged states a
/// consumer reads. A non-strict `<= 0` there says only that the size is
/// non-negative, which leaves a read of slot zero its null path.
pub(crate) fn call_in_proves_receiver_non_empty(program: &mut HirProgram, fn_name: &str) -> bool {
    run(program);
    let Some(size_key) =
        interface::canonical_key(Term::ContainerSize(Place::Param(ParamId::new(0))))
    else {
        return false;
    };
    let Some(f) = find_function(program, fn_name) else {
        return false;
    };
    let mut calls = CallNodes::default();
    calls.visit_body(&f.body);
    calls.ids.iter().any(|id| {
        program
            .call_interface_facts
            .get(id)
            .is_some_and(|d| query_diff(d, 0, size_key, limits::REL_MAX_HOPS) <= -1)
    })
}

/// The node ids of every call in a body.
#[derive(Default)]
struct CallNodes {
    ids: Vec<HirNodeId>,
}

impl CallNodes {
    fn visit_body(&mut self, body: &HirBlock) {
        for stmt in &body.stmts {
            walk_hir_stmt(self, stmt);
        }
        if let Some(result) = &body.result {
            self.visit_expr(result);
        }
    }
}

impl HirVisit for CallNodes {
    fn visit_expr(&mut self, e: &HirExpr) {
        if matches!(e.kind, HirExprKind::Call(_)) {
            self.ids.push(e.id);
        }
        walk_hir_expr(self, e);
    }
}

fn find_function<'a>(
    program: &'a HirProgram,
    fn_name: &str,
) -> Option<&'a axle_hir::program::HirFunction> {
    program
        .iter_user_functions()
        .find(|f| f.name.rsplit(['.', ':']).next() == Some(fn_name))
}

fn constructor_of<'a>(
    program: &'a HirProgram,
    class_name: &str,
) -> Option<&'a axle_hir::program::HirFunction> {
    let class = *TypeIndices::compute(program)
        .class_by_name
        .get(class_name)?;
    program
        .functions
        .iter()
        .find(|f| matches!(f.kind, HirFunctionKind::Constructor { class: of, .. } if of == class))
}

/// What one constructor's exits say of each edge asked, read three ways.
pub(crate) struct ConstructorVerdicts {
    /// Through a [`ConstructorSolves`], on the ask that solves the body.
    pub(crate) first_ask: Vec<ExitVerdict>,
    /// Through the same [`ConstructorSolves`], on the ask that reuses the solve.
    pub(crate) second_ask: Vec<ExitVerdict>,
    /// Off a solve of its own, which nothing else reads.
    pub(crate) solved_alone: Vec<ExitVerdict>,
}

/// The verdicts the constructor of `class_name` gives `edges`, or `None` when
/// the class has none or its body cannot be solved.
pub(crate) fn constructor_verdicts(
    program: &HirProgram,
    class_name: &str,
    edges: &[InvEdge],
) -> Option<ConstructorVerdicts> {
    let helpers = grow_helpers(program);
    let table = MethodTable::build(program);
    let tables = SolveTables {
        program,
        helpers: &helpers,
        table: &table,
    };
    let constructor = constructor_of(program, class_name)?;
    let mut constructors = ConstructorSolves::new(tables);
    let ask = |constructors: &mut ConstructorSolves| -> Option<Vec<ExitVerdict>> {
        let solved = constructors.of(constructor)?;
        Some(edges.iter().map(|&edge| solved.verdict(edge)).collect())
    };
    let first_ask = ask(&mut constructors)?;
    let second_ask = ask(&mut constructors)?;
    let mut alone = SolvedBody::of(constructor, &[], tables)?;
    Some(ConstructorVerdicts {
        first_ask,
        second_ask,
        solved_alone: edges.iter().map(|&edge| alone.verdict(edge)).collect(),
    })
}

/// The field relations the constructor of `class_name` proves at its exits: the
/// candidates the class-invariant verification starts from.
pub(crate) fn constructor_field_relations(program: &HirProgram, class_name: &str) -> Vec<InvEdge> {
    let helpers = grow_helpers(program);
    let table = MethodTable::build(program);
    let tables = SolveTables {
        program,
        helpers: &helpers,
        table: &table,
    };
    constructor_of(program, class_name)
        .and_then(|constructor| SolvedBody::of(constructor, &[], tables))
        .map(|solved| solved.field_relations())
        .unwrap_or_default()
}

/// How many whole-program candidates the fixpoint verifies for `program` — loop
/// invariants and entry preconditions together.
///
/// Re-runs the phases `run` performs up to the fixpoint, so a test can assert on
/// the count without reaching into its internals. `0` means either nothing was
/// proposed or nothing survived; both are the fail-closed outcome.
pub(crate) fn whole_program_verified(program: &mut HirProgram) -> usize {
    let inputs = RelationalInputs::of(program);
    let size_ctx = inputs.size_ctx(program);
    let mut units = inputs.units(program, &size_ctx, Tier::WholeProgram);
    inputs
        .whole_program_states(program, &mut units)
        .map_or(0, |(_, verified)| verified)
}

/// The total number of verified class-invariant edges across the program —
/// non-zero when a container's `keys.length == cap`-style invariant inferred
/// from its constructor survives the assume-guarantee verification.
pub(crate) fn verified_invariant_edges(program: &HirProgram) -> usize {
    let helpers = grow_helpers(program);
    let table = MethodTable::build(program);
    class_invariants(program, &helpers, &table)
        .0
        .values()
        .map(|edges| edges.len())
        .sum()
}

/// Every verified class-invariant edge of the program, classes flattened.
pub(crate) fn verified_class_edges(program: &HirProgram) -> Vec<InvEdge> {
    let helpers = grow_helpers(program);
    let table = MethodTable::build(program);
    class_invariants(program, &helpers, &table)
        .0
        .into_values()
        .flatten()
        .collect()
}

/// `true` when some class has a verified invariant `Field(hi) <= Field(lo)` (a
/// `(Field(hi), Field(lo), c)` edge with `c <= 0`) — e.g. `len <= cap` for
/// `hi`/`lo` = the `len`/`cap` field slots.
pub(crate) fn verified_field_le_field(
    program: &HirProgram,
    hi: FieldIndex,
    lo: FieldIndex,
) -> bool {
    let helpers = grow_helpers(program);
    let table = MethodTable::build(program);
    class_invariants(program, &helpers, &table)
        .0
        .values()
        .flatten()
        .any(|&(h, l, c)| h == Term::Field(hi) && l == Term::Field(lo) && c <= 0)
}

/// `true` when any verified invariant claims a self-field is `<= 0`
/// (`(Field(f), Zero, c)` with `c <= 0`). For a container whose scalar fields are
/// all positive (a capacity, a length that only grows), this must never hold — a
/// `true` means a *constructor-only* relation (`len == 0`) survived as a false
/// class invariant because a field-rebinding method was not verified (e.g. its
/// increment lives in the block's tail expression, not `body.stmts`).
pub(crate) fn claims_a_field_nonpositive(program: &HirProgram) -> bool {
    let helpers = grow_helpers(program);
    let table = MethodTable::build(program);
    class_invariants(program, &helpers, &table)
        .0
        .values()
        .flatten()
        .any(|&(hi, lo, c)| matches!(hi, Term::Field(_)) && matches!(lo, Term::Zero) && c <= 0)
}

/// The Stage-2 substrate: does `fn_name`'s body prove
/// `Param(size_param) < ContainerSize(Param(recv_param))` at every exit, **given**
/// the assumed entry precondition `Param(size_param) <= ContainerSize(Param(
/// recv_param))`? This is the intra-procedural half of the interprocedural
/// discharge — the `if (size < recv.size()) … else recv.add(…)` merge, where the
/// set-branch guard and the add-branch size-effect shift together tighten the
/// assumed `<=` into a strict `<`. Validates the `ContainerSize` seeding + the
/// size-effect call transfers.
pub(crate) fn proves_size_strict_under_precondition(
    program: &HirProgram,
    fn_name: &str,
    recv_param: u32,
    size_param: u32,
) -> bool {
    let helpers = grow_helpers(program);
    let table = MethodTable::build(program);
    let effects = size_effects(program);
    let size_ctx = SizeCtx::build(program, &effects, &table);
    let Some(f) = find_function(program, fn_name) else {
        return false;
    };
    let mut body = f.body.clone();
    let mut scan = Cfg::new_build(Some(&size_ctx), f.receiver_param());
    scan.walk(&mut body);
    if scan.bailed() {
        return false;
    }
    let (Some(size_key), Some(cs_key)) = (
        scan.keys.intern(Term::Param(ParamId::new(size_param))),
        scan.keys
            .intern(Term::ContainerSize(Place::Param(ParamId::new(recv_param)))),
    ) else {
        return false;
    };
    let nonneg = proven_nonneg_locals(&body, NonnegPremise::BoundedExecution);
    let grow_keys = node_grow_keys(&mut scan, &helpers, &table);
    let floor_edges = nonneg_edges(&scan.keys, &nonneg);
    let kills = node_kills(&scan);
    // Seed the assumed precondition `size <= ContainerSize(recv)` at entry.
    let mut entry = Dbc::new();
    tighten(&mut entry, DiffKey::new(size_key, cs_key), 0);
    let edges = SolveEdges {
        nonneg: &floor_edges,
        ..SolveEdges::default()
    };
    let Some(out) = run_dataflow(&scan, &entry, &kills, &grow_keys, edges) else {
        return false;
    };
    let exits = scan.exits();
    !exits.is_empty()
        && exits.iter().all(|&exit| match &out[exit] {
            Lifted::Facts(d) => query_diff(d, size_key, cs_key, limits::REL_MAX_HOPS) <= -1,
            Lifted::Unreached => true,
        })
}
