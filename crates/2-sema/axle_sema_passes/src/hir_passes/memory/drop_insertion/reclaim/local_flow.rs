//! Flow-sensitive refinement for owned-local reassignment reclaim.
//!
//! The flow-*insensitive* gate (`reclaim::local_reclaim`) reclaims a local
//! only when it is never aliased-out *anywhere* in the function. This pass
//! recovers the precision that gate loses: a local aliased early but
//! **freshly reassigned since** uniquely owns its current value, so its
//! *next* superseded value is safe to reclaim.
//!
//! It builds a control-flow graph of the function body and solves a per-slot
//! [`Slot`] lattice to a fixpoint with the kernel worklist engine
//! [`axle_sema_kernel::dataflow::solve_forward`]. A slot is `Unique`
//! after a fresh-allocation assignment (its value has no alias yet) and
//! becomes `Aliased` the moment its value escapes (read into a binding, a
//! return, another lvalue/aggregate, an `own`-arg); a fresh reassignment
//! re-arms it. The reclaim fires at a store where the slot is `Unique`
//! *entering* it — the displaced value provably has no other reference.
//!
//! Safety is conservative by construction. The CFG models linear code, `if`,
//! the four loop forms, `break` / `continue` and nested blocks
//! ([`super::local_cfg`]); **any** other control-flow statement, or a
//! candidate local appearing inside intra-expression control flow
//! (ternary / `??` / value-position block / short-circuit) — where a leaf
//! scan could not be exact — makes the whole function *bail* (`None`), and
//! the caller falls back to the flow-insensitive floor. On any lattice
//! doubt a slot is `Aliased` (no reclaim). It never *removes* a floor site,
//! only adds sites the floor missed. A solve that does not reach a fixpoint
//! yields no site at all — see [`solve_sites`].

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::{HirNodeId, LocalId};

use axle_hir::program::HirFunction;

use axle_sema_kernel::dataflow::lattice::{Lattice, MapLattice};
use axle_sema_kernel::dataflow::{arriving_at, solve_forward, FixpointSpec, ForwardPlan};
use axle_sema_kernel::error::defaults;
use axle_sema_kernel::graph::build::BuiltCfg;

use super::local_cfg::{build_cfg, HandOvers, NodeEffect};
use crate::hir_passes::memory::drop_insertion::program::callee_returns::CalleeReturns;

/// Per-slot ownership state at a program point, **ordered by how much it
/// forbids**: `Unique ⊑ Bottom ⊑ Aliased`.
///
/// The order is what makes this a lattice, and it is not the order the names
/// suggest. `Unique` is the least element — the most precise, most optimistic
/// state, the only one that admits a reclaim — and the two states that block a
/// reclaim sit above it: `Bottom` because the slot may hold nothing yet, and
/// `Aliased` because it may hold a value someone else still points at.
/// Climbing therefore means *losing* the right to reclaim, which is the
/// direction a merge is allowed to move.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Slot {
    /// The slot's current value is uniquely owned — no live alias. ⊥.
    Unique,
    /// No value flows here yet (before the slot's first definition).
    Bottom,
    /// The slot's current value may be aliased — freeing it is unsafe. ⊤.
    Aliased,
}

/// The number of times one slot can strictly ascend: `Unique → Bottom →
/// Aliased`. It is what turns the solver's budget into a bound rather than a
/// guess, so it is declared here, next to the order it counts.
const SLOT_HEIGHT: u32 = 2;

impl Slot {
    /// Position in the order — the one place the ranking lives, so
    /// [`Lattice::le`] and [`Lattice::join`] cannot disagree about it.
    fn rank(self) -> u8 {
        match self {
            Slot::Unique => 0,
            Slot::Bottom => 1,
            Slot::Aliased => 2,
        }
    }
}

impl Lattice for Slot {
    /// ⊥ — uniquely owned. The optimistic seed a least-fixpoint ascent starts
    /// every node at, and the only state that admits a reclaim.
    fn bottom() -> Self {
        Slot::Unique
    }

    /// ⊤ — possibly aliased, the state that proves nothing. It is also the
    /// absent-key default of the [`State`] environment, so an unmentioned slot
    /// reads as the answer that blocks a reclaim.
    fn top() -> Self {
        Slot::Aliased
    }

    /// The join is `max` over [`Slot::rank`]: a value aliased on any path is
    /// aliased at the merge, and a slot undefined on some path is undefined at
    /// the merge unless something worse already applies.
    fn join(&self, other: &Self) -> Self {
        if self.rank() >= other.rank() {
            *self
        } else {
            *other
        }
    }

    fn le(&self, other: &Self) -> bool {
        self.rank() <= other.rank()
    }
}

/// The dataflow state: the [`Slot`] proven for each candidate local (dense
/// index). An absent key reads as `Aliased` — the [`MapLattice`] canonical
/// form, and the conservative answer.
type State = MapLattice<usize, Slot>;

/// The environment that claims every slot uniquely owned — the lattice ⊥, and
/// the identity of the merge.
fn all_unique(k: usize) -> State {
    let mut s = State::new();
    for c in 0..k {
        s.set(c, Slot::Unique);
    }
    s
}

/// The environment at the function's entry: no slot has been defined yet.
fn all_bottom(k: usize) -> State {
    let mut s = State::new();
    for c in 0..k {
        s.set(c, Slot::Bottom);
    }
    s
}

/// The reclaim store sites (assignment-expression ids) proven safe by the
/// flow-sensitive analysis, or `None` if the function's control flow is not
/// modellable (the caller then uses the flow-insensitive floor only).
///
/// `candidates` are the locals the value gates have already cleared — this
/// only decides *where* each is uniquely owned, never *whether* it may be
/// reclaimed at all. The rule that admits one lives with the gates:
/// `reclaim::local_reclaim::flow_extra_sites`.
pub(super) fn flow_sensitive_sites(
    f: &HirFunction,
    callees: CalleeReturns<'_>,
    candidates: &HashSet<LocalId>,
    hand_overs: &HandOvers,
) -> Option<HashSet<HirNodeId>> {
    if candidates.is_empty() {
        return Some(HashSet::new());
    }
    let cand_index: HashMap<LocalId, usize> = candidates
        .iter()
        .enumerate()
        .map(|(i, id)| (*id, i))
        .collect();
    let cfg = build_cfg(f, &cand_index, callees, hand_overs)?;

    // A solve that did not reach a fixpoint proves nothing, so it contributes
    // no site and the caller keeps its flow-insensitive floor alone.
    Some(solve_sites(&cfg, candidates.len(), None).unwrap_or_default())
}

/// Solve the slot lattice over `cfg` and read the reclaim sites off it, or
/// `None` when the solve did not reach a fixpoint.
///
/// The refusal is the point, and it is the solver's outcome type that carries
/// it rather than a flag this function could forget to test. A truncated
/// ascent is a state whose nodes still hold values their predecessors have
/// outgrown: a slot can read `Unique` simply because the `Aliased` a back edge
/// carries has not arrived yet. Emitting a reclaim there frees a value another
/// binding still points at — a use-after-free — whereas emitting none costs a
/// reclaim the floor would have missed. [`axle_sema_kernel::dataflow::Solved`]
/// hands the state back for a converged solve **and for nothing else**, so the
/// unsafe reading is not expressible.
///
/// `latency_cap` lowers the solver's proved budget; `None` takes the bound
/// `nodes · (height + 1) + 1`, which a monotone ascent cannot exceed.
fn solve_sites(
    cfg: &BuiltCfg<NodeEffect>,
    k: usize,
    latency_cap: Option<u32>,
) -> Option<HashSet<HirNodeId>> {
    let plan = ForwardPlan {
        entry: all_bottom(k),
        init: all_unique(k),
        meet: |_node: usize, pairs: &[(usize, State)]| {
            pairs
                .iter()
                .fold(all_unique(k), |acc, (_, s)| Lattice::join(&acc, s))
        },
        // The domain has finite height, so the plain join is a widening: it
        // over-approximates itself and the chain stabilises on its own.
        widen: |_node: usize, prev: &State, cand: &State| Lattice::join(prev, cand),
        transfer: |node: usize, in_state: &State| match cfg.nodes().get(node) {
            Some(effect) => transfer(effect, in_state),
            // Unreachable: `BuiltCfg` mints every id it stores. Carrying the
            // in-state through is the identity, so a malformed graph would
            // lose precision rather than invent a reclaim.
            None => in_state.clone(),
        },
        spec: FixpointSpec {
            lattice_height: (k as u32).saturating_mul(SLOT_HEIGHT),
            latency_cap,
            widen_delay: defaults::WIDEN_DELAY,
        },
    };
    let out = solve_forward(cfg, &plan).trusted()?;

    // A store is a reclaim site iff its slot is `Unique` entering the node AND
    // the store does not escape it: an RHS re-capturing the old value
    // (`s = new C(s)`) aliases it into the new one, so the displaced value is
    // not free to reclaim even when uniquely owned on entry.
    let mut sites = HashSet::new();
    for (node, effect) in cfg.nodes().iter().enumerate() {
        if let Some((cand, assign_id)) = effect.store {
            let entry = arriving_at(cfg, &plan, &out, node).get(&cand);
            if entry == Slot::Unique && !effect.escapes.contains(&cand) {
                sites.insert(assign_id);
            }
        }
    }
    Some(sites)
}

/// Apply a node's effect to the in-state: escapes first (a value read out
/// then overwritten in the same node still counts as aliased before the
/// overwrite), then the fresh definition re-arms the slot to `Unique`.
///
/// Monotone by construction — every slot it touches becomes a constant, and
/// every slot it does not touch is carried through — which is what entitles
/// the solver's ascent check to be a proof of termination rather than a
/// tripwire.
fn transfer(effect: &NodeEffect, in_state: &State) -> State {
    let mut s = in_state.clone();
    for &c in &effect.escapes {
        s.set(c, Slot::Aliased);
    }
    // A slot re-bound to a value this node did not allocate. Applied with the
    // escapes and before the definitions, so a node that both re-binds and
    // freshly defines a slot — which no assignment does, but a future effect
    // might — lands on the definition rather than on the alias.
    for &c in &effect.aliases_after {
        s.set(c, Slot::Aliased);
    }
    for &c in &effect.defs {
        s.set(c, Slot::Unique);
    }
    s
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{LocalId, TypeId};
    use axle_hir_core::ty::{ArraySize, HirType};
    use axle_hir_core::verdict::HirAllocStrategy;

    use axle_hir::expr::{HirAllocation, HirAssignExpr, HirExpr, HirExprKind, HirLValue};
    use axle_hir::program::{HirFunction, HirProgram};
    use axle_hir::stmt::{
        HirBlock, HirForLoopStmt, HirForOfStmt, HirForPattern, HirIfStmt, HirStmt, HirStmtKind,
        HirVariableDecl, HirWhileStmt,
    };

    use axle_sema_facts::ownership::retention::OwnershipFacts;

    use crate::hir_passes::memory::drop_insertion::program::callee_returns::ProgramCallees;

    use super::*;

    fn arr() -> HirType {
        HirType::Array {
            size: ArraySize::Dynamic,
            elem: Box::new(HirType::I8),
        }
    }
    fn ex(id: u32, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(id), Span::dummy(), arr(), kind)
    }
    fn fresh(id: u32) -> HirExpr {
        ex(id, HirExprKind::ArrayInit(vec![]))
    }
    fn decl(lid: u32, init: HirExpr) -> HirStmt {
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(lid),
                name: format!("l{lid}"),
                ty: arr(),
                init: Some(init),
                mutability: Default::default(),
            }),
            Span::dummy(),
        )
    }
    fn reassign(assign_id: u32, lid: u32, value: HirExpr) -> HirStmt {
        let assign = ex(
            assign_id,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(lid)),
                value: Box::new(value),
            }),
        );
        HirStmt::new(HirStmtKind::Expression(assign), Span::dummy())
    }
    fn sites(stmts: Vec<HirStmt>, candidates: &[u32]) -> HashSet<HirNodeId> {
        try_sites(stmts, candidates).expect("the body is modellable")
    }
    fn try_sites(stmts: Vec<HirStmt>, candidates: &[u32]) -> Option<HashSet<HirNodeId>> {
        let f = HirFunction {
            body: HirBlock::new(stmts, Span::dummy()),
            ..Default::default()
        };
        let mut p = HirProgram::new();
        p.push_function(f);
        let facts = OwnershipFacts::build(&p);
        let callees = ProgramCallees::solved_returns(&p, &facts);
        let cands: HashSet<LocalId> = candidates.iter().copied().map(LocalId::new).collect();
        flow_sensitive_sites(
            &p.functions[0],
            callees.returns(),
            &cands,
            &HandOvers::default(),
        )
    }
    fn test_value(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(id),
            Span::dummy(),
            HirType::Bool,
            HirExprKind::BoolLiteral(true),
        )
    }
    fn stmt(kind: HirStmtKind) -> HirStmt {
        HirStmt::new(kind, Span::dummy())
    }
    fn block(stmts: Vec<HirStmt>) -> HirBlock {
        HirBlock::new(stmts, Span::dummy())
    }
    fn while_loop(body: Vec<HirStmt>) -> HirStmt {
        stmt(HirStmtKind::While(HirWhileStmt {
            condition: test_value(900),
            body: block(body),
            bounds_prechecks: Vec::new(),
            meta: Default::default(),
        }))
    }
    fn when(then: HirStmt) -> HirStmt {
        stmt(HirStmtKind::If(HirIfStmt {
            condition: test_value(901),
            then_block: block(vec![then]),
            else_arm: None,
        }))
    }
    fn for_of(iterable: HirExpr, body: Vec<HirStmt>) -> HirStmt {
        stmt(HirStmtKind::ForOf(HirForOfStmt {
            pattern: HirForPattern::Identifier(ELEMENT),
            iterable,
            body: block(body),
            bounds_prechecks: Vec::new(),
            has_outer_continue: false,
            meta: Default::default(),
        }))
    }
    fn for_loop(update: HirExpr) -> HirStmt {
        stmt(HirStmtKind::ForLoop(HirForLoopStmt {
            init: None,
            condition: Some(test_value(902)),
            update: Some(update),
            body: block(vec![when(stmt(HirStmtKind::Continue))]),
            bounds_prechecks: Vec::new(),
            meta: Default::default(),
        }))
    }

    /// The binding a `for-of` fixture iterates with.
    const ELEMENT: LocalId = LocalId::new(50);
    /// A local the fixtures never declare as a candidate.
    const OTHER: LocalId = LocalId::new(7);

    #[test]
    fn test_flow_reclaims_only_where_uniquely_owned_after_aliasing() {
        // `let s = fresh; let a = s; s = fresh@10; s = fresh@20`.
        // `a` aliases s's first value, so s is NOT uniquely owned at @10, but
        // IS at @20 (a holds the original buffer, not @10's) — the precision
        // the flow-insensitive floor cannot express.
        let s = sites(
            vec![
                decl(0, fresh(1)),
                decl(1, ex(2, HirExprKind::Local(LocalId::new(0)))), // let a = s
                reassign(10, 0, fresh(11)),
                reassign(20, 0, fresh(21)),
            ],
            &[0],
        );
        assert!(
            !s.contains(&HirNodeId::new(10)),
            "aliased at @10 → no reclaim"
        );
        assert!(
            s.contains(&HirNodeId::new(20)),
            "uniquely owned at @20 → reclaim"
        );
    }

    #[test]
    fn test_flow_reclaims_every_store_of_a_never_aliased_local() {
        // `let s = fresh; s = fresh@10; s = fresh@20` — never aliased, so
        // uniquely owned at every store.
        let s = sites(
            vec![
                decl(0, fresh(1)),
                reassign(10, 0, fresh(11)),
                reassign(20, 0, fresh(21)),
            ],
            &[0],
        );
        assert!(s.contains(&HirNodeId::new(10)) && s.contains(&HirNodeId::new(20)));
    }

    #[test]
    fn test_flow_self_capturing_store_is_not_a_site() {
        // `let s = fresh; s = new C(s)@10` — s is Unique entering @10, but the
        // RHS re-captures s in the new object (ctor-arg escape), so the
        // displaced value is not free to reclaim: NOT a site.
        let capturing = ex(
            11,
            HirExprKind::HeapAlloc(HirAllocation {
                escape: Default::default(),
                ctor: Default::default(),
                ctor_fid: None,
                ty: TypeId::new(1),
                args: vec![ex(12, HirExprKind::Local(LocalId::new(0)))],
                strategy: HirAllocStrategy::LibcUnzeroed,
                unwind: Default::default(),
            }),
        );
        let s = sites(vec![decl(0, fresh(1)), reassign(10, 0, capturing)], &[0]);
        assert!(!s.contains(&HirNodeId::new(10)));
    }

    /// `while { s = fresh@10; if (c) { break; } }` — a `break` is modelled, so
    /// the function keeps its flow answer and every round's store is a site.
    #[test]
    fn test_flow_reclaims_a_store_in_a_loop_left_by_a_break() {
        let s = sites(
            vec![
                decl(0, fresh(1)),
                while_loop(vec![
                    reassign(10, 0, fresh(11)),
                    when(stmt(HirStmtKind::Break)),
                ]),
            ],
            &[0],
        );
        assert!(s.contains(&HirNodeId::new(10)));
    }

    /// `while { s = fresh@10; let a = s; if (c) { continue; } s = fresh@20; }`.
    /// The `continue` carries the aliased state back to the header, so the
    /// round after it reaches @10 with `a` still holding what `s` holds: not a
    /// site. A graph that dropped the `continue` edge would free that buffer.
    #[test]
    fn test_flow_continue_carries_an_alias_back_to_the_loop_header() {
        let s = sites(
            vec![
                decl(0, fresh(1)),
                while_loop(vec![
                    reassign(10, 0, fresh(11)),
                    decl(1, ex(12, HirExprKind::Local(LocalId::new(0)))),
                    when(stmt(HirStmtKind::Continue)),
                    reassign(20, 0, fresh(21)),
                ]),
            ],
            &[0],
        );
        assert!(
            !s.contains(&HirNodeId::new(10)),
            "the continue edge aliases @10"
        );
        assert!(!s.contains(&HirNodeId::new(20)), "`a` aliases @20");
    }

    /// Control for the test above: without the `continue`, the latch reaches
    /// the header from @20 alone and @10 is uniquely owned.
    #[test]
    fn test_flow_without_a_continue_the_loop_store_is_a_site() {
        let s = sites(
            vec![
                decl(0, fresh(1)),
                while_loop(vec![
                    reassign(10, 0, fresh(11)),
                    decl(1, ex(12, HirExprKind::Local(LocalId::new(0)))),
                    reassign(20, 0, fresh(21)),
                ]),
            ],
            &[0],
        );
        assert!(s.contains(&HirNodeId::new(10)));
    }

    /// A `for-of` body is modelled; the store in it is a site when the loop
    /// iterates something else.
    #[test]
    fn test_flow_reclaims_a_store_in_a_for_of_body() {
        let other = ex(30, HirExprKind::Local(OTHER));
        let s = sites(
            vec![
                decl(0, fresh(1)),
                for_of(other, vec![reassign(10, 0, fresh(11))]),
            ],
            &[0],
        );
        assert!(s.contains(&HirNodeId::new(10)));
    }

    /// `for (x of s) { s = fresh@10 }` — the loop holds the buffer it walks, so
    /// the store inside it must not free that buffer.
    #[test]
    fn test_flow_store_into_the_iterated_local_is_not_a_site() {
        let iterated = ex(30, HirExprKind::Local(LocalId::new(0)));
        let s = sites(
            vec![
                decl(0, fresh(1)),
                for_of(iterated, vec![reassign(10, 0, fresh(11))]),
            ],
            &[0],
        );
        assert!(!s.contains(&HirNodeId::new(10)));
    }

    /// A `for` update the `continue` skips in the graph must not carry a
    /// candidate's store: the function falls back to the floor.
    #[test]
    fn test_flow_refuses_a_for_update_that_stores_a_candidate() {
        let update = ex(
            40,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(0)),
                value: Box::new(fresh(41)),
            }),
        );
        let found = try_sites(vec![decl(0, fresh(1)), for_loop(update)], &[0]);
        assert!(found.is_none());
    }

    /// Control: an update that touches no candidate keeps the flow answer.
    #[test]
    fn test_flow_admits_a_for_update_over_other_locals() {
        let update = ex(
            40,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(OTHER),
                value: Box::new(test_value(41)),
            }),
        );
        let found = try_sites(vec![decl(0, fresh(1)), for_loop(update)], &[0]);
        assert!(found.is_some());
    }

    /// The slot order is a **total** order, and every lattice law the solver
    /// relies on follows from that. Exhaustive over the three-element domain,
    /// so a re-ranking that broke antisymmetry or made the join disagree with
    /// the order could not pass.
    #[test]
    fn test_slot_join_is_the_max_of_a_total_order() {
        let all = [Slot::Unique, Slot::Bottom, Slot::Aliased];
        for a in all {
            for b in all {
                let j = Lattice::join(&a, &b);
                assert_eq!(j, Lattice::join(&b, &a), "join must commute: {a:?} {b:?}");
                assert!(a.le(&j) && b.le(&j), "join must dominate both: {a:?} {b:?}");
                assert!(
                    a.le(&b) || b.le(&a),
                    "the order must be total: {a:?} vs {b:?}"
                );
                for c in all {
                    assert_eq!(
                        Lattice::join(&Lattice::join(&a, &b), &c),
                        Lattice::join(&a, &Lattice::join(&b, &c)),
                        "join must associate"
                    );
                }
            }
            assert!(
                <Slot as Lattice>::bottom().le(&a) && a.le(&<Slot as Lattice>::top()),
                "⊥ ⊑ {a:?} ⊑ ⊤"
            );
        }
    }

    /// A three-statement chain over one candidate slot: node 0 defines it
    /// fresh, node 1 is unrelated, node 2 is the reclaim-candidate store.
    /// Built through the real descent, so the shape it solves over is the one
    /// production builds and not a hand-drawn adjacency.
    fn chain_cfg() -> BuiltCfg<NodeEffect> {
        let f = HirFunction {
            body: HirBlock::new(
                vec![
                    decl(0, fresh(1)),
                    decl(1, fresh(2)),
                    reassign(42, 0, fresh(43)),
                ],
                Span::dummy(),
            ),
            ..Default::default()
        };
        let mut p = HirProgram::new();
        p.push_function(f);
        let facts = OwnershipFacts::build(&p);
        let callees = ProgramCallees::solved_returns(&p, &facts);
        let cand_index: HashMap<LocalId, usize> = [(LocalId::new(0), 0usize)].into_iter().collect();
        build_cfg(
            &p.functions[0],
            &cand_index,
            callees.returns(),
            &HandOvers::default(),
        )
        .expect("a linear body is modellable")
    }

    #[test]
    fn test_solve_sites_emits_the_store_when_the_lattice_converged() {
        let cfg = chain_cfg();
        let sites = solve_sites(&cfg, 1, None).expect("a chain converges within its proved budget");
        assert!(
            sites.contains(&HirNodeId::new(42)),
            "the slot is uniquely owned entering the store"
        );
    }

    #[test]
    fn test_solve_sites_reports_no_site_when_the_lattice_did_not_converge() {
        // Two node re-evaluations leave the three-node chain one short of
        // stability while its state already says `Unique` at the store.
        // Trusting that state is how a reclaim lands on a still-aliased value,
        // so the whole solve is refused instead.
        let cfg = chain_cfg();
        assert!(
            solve_sites(&cfg, 1, Some(2)).is_none(),
            "a capped-out ascent must yield no site at all"
        );
    }
}
