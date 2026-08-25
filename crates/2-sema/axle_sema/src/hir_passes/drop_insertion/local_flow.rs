//! Flow-sensitive refinement for owned-local reassignment reclaim.
//!
//! The flow-*insensitive* gate ([`super::local_reclaim`]) reclaims a local
//! only when it is never aliased-out *anywhere* in the function. This pass
//! recovers the precision that gate loses: a local aliased early but
//! **freshly reassigned since** uniquely owns its current value, so its
//! *next* superseded value is safe to reclaim.
//!
//! It builds a control-flow graph of the function body and solves a per-slot
//! `Unique`/`Aliased` lattice to a fixpoint with the kernel engine
//! [`axle_sema_kernel::dataflow::forward_dataflow_converged`]. A slot is `Unique`
//! after a fresh-allocation assignment (its value has no alias yet) and
//! becomes `Aliased` the moment its value escapes (read into a binding, a
//! return, another lvalue/aggregate, an `own`-arg); a fresh reassignment
//! re-arms it. The reclaim fires at a store where the slot is `Unique`
//! *entering* it — the displaced value provably has no other reference.
//!
//! Safety is conservative by construction. The CFG models only linear code,
//! `if`, `while`, and nested blocks; **any** other control-flow statement,
//! or a candidate local appearing inside intra-expression control flow
//! (ternary / `??` / value-position block / short-circuit) — where a leaf
//! scan could not be exact — makes the whole function *bail* (`None`), and
//! the caller falls back to the flow-insensitive floor. On any lattice
//! doubt a slot is `Aliased` (no reclaim). It never *removes* a floor site,
//! only adds sites the floor missed. A solve that runs out of rounds yields no
//! site at all — see [`solve_sites`].

use std::collections::{HashMap, HashSet};

use super::local_cfg::{build_cfg, NodeEffect};
use crate::hir_shared::ownership_facts::OwnershipFacts;
use axle_common::limits;
use axle_hir::{HirFunction, HirNodeId};
use axle_sema_kernel::dataflow::forward_dataflow_converged;

/// Per-slot ownership state at a program point.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Slot {
    /// No value flows here yet (before the slot's first definition).
    Bottom,
    /// The slot's current value is uniquely owned — no live alias.
    Unique,
    /// The slot's current value may be aliased — freeing it is unsafe.
    Aliased,
}

/// Meet of two slot states: `Unique` only when both agree; `Aliased`
/// dominates (a value aliased on any path is aliased at the merge); a
/// `Bottom`/`Unique` mix stays `Bottom` (undefined on some path → not
/// reclaimable). Both non-`Unique` states block the reclaim.
fn meet_slot(a: Slot, b: Slot) -> Slot {
    match (a, b) {
        (x, y) if x == y => x,
        (Slot::Aliased, _) | (_, Slot::Aliased) => Slot::Aliased,
        _ => Slot::Bottom,
    }
}

/// The dataflow state: one [`Slot`] per candidate local (dense index).
type State = Vec<Slot>;

/// The reclaim store sites (assignment-expression ids) proven safe by the
/// flow-sensitive analysis, or `None` if the function's control flow is not
/// modellable (the caller then uses the flow-insensitive floor only).
///
/// `candidates` are the locals already cleared by the value gates
/// (reclaimable type, fresh initialiser, every assigned value a
/// non-huge fresh allocation) — this only decides *where* each is
/// uniquely owned.
pub(super) fn flow_sensitive_sites(
    f: &HirFunction,
    facts: &OwnershipFacts,
    candidates: &HashSet<u32>,
) -> Option<HashSet<HirNodeId>> {
    if candidates.is_empty() {
        return Some(HashSet::new());
    }
    let cand_index: HashMap<u32, usize> = candidates
        .iter()
        .enumerate()
        .map(|(i, id)| (*id, i))
        .collect();
    let cfg = build_cfg(f, &cand_index, facts)?;
    let preds = cfg.preds();
    let effects = cfg.nodes();

    let k = candidates.len();
    // A solve that ran out of rounds proves nothing, so it contributes no
    // site and the caller keeps its flow-insensitive floor alone.
    Some(solve_sites(preds, effects, k, round_cap(preds.len(), k)).unwrap_or_default())
}

/// The round budget for a body of `nodes` CFG nodes over `slots` candidate
/// locals: the propagation diameter plus
/// [`limits::DROP_FLOW_ROUND_SLACK`], which documents which way exhausting
/// it runs.
fn round_cap(nodes: usize, slots: usize) -> u32 {
    (nodes as u32)
        .saturating_add(slots as u32)
        .saturating_add(limits::DROP_FLOW_ROUND_SLACK)
}

/// Solve the slot lattice over `preds` and read the reclaim sites off it, or
/// `None` when the solve did not reach a fixpoint within `max_rounds`.
///
/// The refusal is the point. A capped-out ascent is a state whose nodes still
/// hold values their predecessors have outgrown: a slot can read `Unique`
/// simply because the `Aliased` a back edge carries has not arrived yet.
/// Emitting a reclaim there frees a value another binding still points at — a
/// use-after-free — whereas emitting none costs a reclaim the floor would have
/// missed. So the state is discarded rather than consumed behind a flag.
/// # Why `forward_dataflow_converged` and not `worklist::solve_forward`
///
/// The kernel's worklist solver requires a monotone domain, and this one is
/// not: `meet_slot` sends `Unique ⊓ Aliased` **up** to `Aliased` and
/// `Bottom ⊓ Unique` **down** to `Bottom`. Both readings are deliberate — a
/// value aliased on any path is aliased at the merge, and a slot undefined on
/// some path is not reclaimable — but together they are not one order, so the
/// solver reports `NonMonotone` and declines to hand back a state. Measured,
/// not assumed: wiring it answers `NonMonotone` on a two-node chain.
///
/// Making the domain a lattice is a change to what this pass proves, with its
/// own guards; until then the round-based solver is the one whose contract
/// this domain meets.
fn solve_sites(
    preds: &[Vec<usize>],
    effects: &[NodeEffect],
    k: usize,
    max_rounds: u32,
) -> Option<HashSet<HirNodeId>> {
    // Solve the lattice: entry = all Bottom, bottom seed = all Bottom.
    let fx = forward_dataflow_converged(
        preds,
        vec![Slot::Bottom; k],
        vec![Slot::Bottom; k],
        |ins: &[State]| meet_states(ins, k),
        |node: usize, in_state: &State| transfer(&effects[node], in_state),
        max_rounds,
    );
    if !fx.converged {
        return None;
    }
    let out = fx.state;

    // A store is a reclaim site iff its slot is `Unique` *entering* the node
    // AND the store node does not itself escape the slot — an RHS that
    // re-captures the old value (`s = new C(s)`) aliases it into the new
    // value, so the displaced value is not free to reclaim even when it was
    // uniquely owned on entry (the escape lands in the out-state, not entry).
    let mut sites = HashSet::new();
    for (node, effect) in effects.iter().enumerate() {
        if let Some((cand, assign_id)) = effect.store {
            let entry = node_in_state(&out, preds, node, cand, k);
            if entry == Slot::Unique && !effect.escapes.contains(&cand) {
                sites.insert(assign_id);
            }
        }
    }
    Some(sites)
}

/// The in-state of `node` for candidate `cand`: `entry` (Bottom) when it has
/// no predecessors, else the meet of its predecessors' out-states.
fn node_in_state(out: &[State], preds: &[Vec<usize>], node: usize, cand: usize, k: usize) -> Slot {
    if preds[node].is_empty() {
        Slot::Bottom
    } else {
        let ins: Vec<State> = preds[node].iter().map(|&p| out[p].clone()).collect();
        meet_states(&ins, k)[cand]
    }
}

/// Elementwise meet of several predecessor states (never called empty).
fn meet_states(ins: &[State], k: usize) -> State {
    let mut acc = ins[0].clone();
    for s in &ins[1..] {
        for (a, b) in acc.iter_mut().zip(s.iter()) {
            *a = meet_slot(*a, *b);
        }
    }
    acc.resize(k, Slot::Bottom);
    acc
}

/// Apply a node's effect to the in-state: escapes first (a value read out
/// then overwritten in the same node still counts as aliased before the
/// overwrite), then the fresh definition re-arms the slot to `Unique`.
fn transfer(effect: &NodeEffect, in_state: &State) -> State {
    let mut s = in_state.clone();
    for &c in &effect.escapes {
        s[c] = Slot::Aliased;
    }
    for &c in &effect.defs {
        s[c] = Slot::Unique;
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{
        ArraySize, HirAllocStrategy, HirAllocation, HirAssignExpr, HirBlock, HirExpr, HirExprKind,
        HirFunction, HirLValue, HirProgram, HirStmt, HirStmtKind, HirType, HirVariableDecl,
        LocalId, TypeId,
    };

    fn arr() -> HirType {
        HirType::Array {
            size: ArraySize::Dynamic,
            elem: Box::new(HirType::I8),
        }
    }
    fn ex(id: u32, kind: HirExprKind) -> HirExpr {
        HirExpr::new(axle_hir::HirNodeId::new(id), Span::dummy(), arr(), kind)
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
        let f = HirFunction {
            body: HirBlock::new(stmts, Span::dummy()),
            ..Default::default()
        };
        let mut p = HirProgram::new();
        p.push_function(f);
        let facts = OwnershipFacts::build(&p);
        let cands: HashSet<u32> = candidates.iter().copied().collect();
        flow_sensitive_sites(&p.functions[0], &facts, &cands).expect("linear body is modellable")
    }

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
                ctor: Default::default(),
                ty: TypeId::new(1),
                args: vec![ex(12, HirExprKind::Local(LocalId::new(0)))],
                strategy: HirAllocStrategy::LibcMalloc,
                unwind: Default::default(),
            }),
        );
        let s = sites(vec![decl(0, fresh(1)), reassign(10, 0, capturing)], &[0]);
        assert!(!s.contains(&HirNodeId::new(10)));
    }

    /// A three-node chain over one candidate slot: node 0 defines it fresh,
    /// node 1 forwards, node 2 is the reclaim-candidate store. The Jacobi
    /// solve needs three rounds to confirm stability, and the state after two
    /// rounds already reads `Unique` entering node 2 — so a solver that
    /// consumed its capped state would emit the site.
    fn chain_effects() -> (Vec<Vec<usize>>, Vec<NodeEffect>) {
        let preds = vec![vec![], vec![0], vec![1]];
        let effects = vec![
            NodeEffect {
                defs: vec![0],
                escapes: Vec::new(),
                store: None,
            },
            NodeEffect {
                defs: Vec::new(),
                escapes: Vec::new(),
                store: None,
            },
            NodeEffect {
                defs: vec![0],
                escapes: Vec::new(),
                store: Some((0, HirNodeId::new(42))),
            },
        ];
        (preds, effects)
    }

    #[test]
    fn test_solve_sites_emits_the_store_when_the_lattice_converged() {
        let (preds, effects) = chain_effects();
        let sites = solve_sites(&preds, &effects, 1, 8).expect("a chain converges within 8 rounds");
        assert!(
            sites.contains(&HirNodeId::new(42)),
            "the slot is uniquely owned entering the store"
        );
    }

    #[test]
    fn test_solve_sites_reports_no_site_when_the_lattice_did_not_converge() {
        // Two rounds leave the solve one round short of stability while its
        // state already says `Unique` at the store. Trusting that state is
        // how a reclaim lands on a still-aliased value, so the whole solve is
        // refused instead.
        let (preds, effects) = chain_effects();
        assert!(
            solve_sites(&preds, &effects, 1, 2).is_none(),
            "a capped-out ascent must yield no site at all"
        );
    }

    #[test]
    fn test_round_cap_grows_with_the_graph_and_the_slot_count() {
        assert_eq!(round_cap(3, 1), 4 + limits::DROP_FLOW_ROUND_SLACK);
        assert_eq!(round_cap(0, 0), limits::DROP_FLOW_ROUND_SLACK);
    }
}
