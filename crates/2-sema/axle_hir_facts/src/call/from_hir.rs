//! HIR → the kernel's graph: the translation R-09 keeps on this side.
//!
//! Entry: a whole [`HirProgram`]. Exit: an [`axle_sema_kernel::graph::cfg::CfgGraph`]
//! carrying one node per function, whose payload **is** the [`FunctionId`] and
//! whose edges are the calls that reach a known body.
//!
//! # Why this is a function and not a type
//!
//! There is no `CallGraph` struct here. A wrapper would forward `succ`,
//! `preds`, `nodes` and `node_count` straight through to `CfgGraph`: an
//! indirection that adds nothing, hides which guarantees are the kernel's,
//! and invites a sixth method that is *not* a forward. Consumers hold the
//! kernel type and call the kernel's accessors.
//!
//! # What lives here, and what does not
//!
//! Here: reading a call site — a `Call` expression, an allocation's
//! constructor, or the base constructor a `super(...)` statement runs —
//! resolving it to a callee, and handing the pair to the kernel. That is all
//! this module may do — the kernel cannot name `HirProgram` or `HirExpr`
//! (R-09, `check_l0_purity.sh`), so somebody on the Axle side has to turn
//! "this function calls that one" into "node *m* is a successor of node *n*".
//!
//! Not here: the graph itself. The node table, the id validation, the
//! adjacency lists and both directions of traversal are
//! [`CfgGraph`]'s. Writing `adjacency[i].push(j)` over a bare
//! `Vec<Vec<usize>>` would be a second graph structure with none of the
//! guarantees: the index panics on a bad `i` and never checks `j` at all,
//! where `add_edge` refuses both and leaves the graph untouched on refusal.
//!
//! # Both directions come free
//!
//! An edge is recorded as `add_edge(caller, callee)`, which makes the caller a
//! *predecessor* of the callee. So [`CfgGraph::preds`] answers "who calls this"
//! and [`CfgGraph::succ`] answers "what does this call" — the two relations the
//! six interprocedural passes were each building separately, from one table.
//!
//! # What it deliberately does not carry
//!
//! The sites that did **not** resolve. A consumer whose verdict turns on an
//! unknown callee cannot read that verdict off a graph of known edges, and the
//! five consumers want different answers there — `may_throw` reads an
//! unresolved site as "may throw", `nofree` as "may free". Collapsing those
//! into one default is what this module exists to stop, so an unresolved site
//! is classified at the walk through [`super::resolve::resolve_target`] and the
//! policy is named by the pass that holds it.

use std::collections::{HashMap, HashSet};
use std::mem;

use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{FunctionId, HirExpr, HirExprKind, HirProgram, HirStmt, HirStmtKind, TypeId};

use axle_sema_kernel::graph::cfg::{CfgError, CfgGraph};

use super::edge::CallEdge;
use super::resolve::{resolve_alloc, resolve_target, CtorIndex, FunctionIndex};

/// How a vtable slot is treated.
#[derive(Debug)]
pub enum TraitPolicy<'a> {
    /// The caller holds no dispatch rows: a slot is reported unresolved.
    Opaque,
    /// The caller holds the rows, keyed by trait: a slot becomes a precise
    /// edge to every body it can reach.
    Expand(&'a HashMap<TypeId, Vec<Vec<FunctionId>>>),
}

/// What one build produces: the graph, and what it could not resolve.
///
/// A plain pair of fields, deliberately without accessors — a method here
/// would either forward to `CfgGraph` (an indirection that hides whose
/// guarantee it is) or hide the unresolved half from a reader skimming the
/// type.
#[derive(Debug)]
pub struct CallSites {
    /// One node per function, payload `FunctionId`. `preds()` answers "who
    /// calls this", `succ()` answers "what does this call".
    pub graph: CfgGraph<FunctionId>,
    /// Per caller node, the sites whose callee could not be named — with the
    /// [`CallEdge`] saying why, so each consumer applies its own direction.
    pub unresolved: Vec<Vec<CallEdge>>,
}

/// Build the direct-call graph over resolved bodies, one walk per body.
///
/// Node `i` is `program.functions[i]` and carries its `FunctionId` as payload,
/// so there is no adjacency list and parallel id vector to keep aligned.
///
/// # Errors
/// [`CfgError`] when an edge names a node outside the graph. It cannot happen —
///   every index comes from the table that pushed the nodes — but it is
/// propagated rather than swallowed: a dropped edge is a call the fixpoints
/// never learn about, and *that* is silent. `may_throw` would stop tainting
/// through it; `nofree` would call a freeing callee clean. The failure a
/// default would hide is worse than the one it avoids.
pub fn build(program: &HirProgram, traits: TraitPolicy<'_>) -> Result<CallSites, CfgError> {
    let mut graph = CfgGraph::new();
    for f in &program.functions {
        graph.push(f.id, &[])?;
    }

    let index_of = FunctionIndex::new(program);

    let ctors = CtorIndex::build_with(program, &index_of);
    let mut unresolved: Vec<Vec<CallEdge>> = vec![Vec::new(); program.functions.len()];
    for (caller, f) in program.functions.iter().enumerate() {
        let mut scan = EdgeScan {
            program,
            ctors: &ctors,
            traits: &traits,
            callees: HashSet::new(),
            unresolved: Vec::new(),
        };
        walk_hir_block(&mut scan, &f.body);
        for callee in mem::take(&mut scan.callees) {
            // A callee the table cannot situate is opaque *to this graph*:
            // reported, not dropped. Dropping it would read as "calls
            // nothing", and a pass whose verdict turns on an unknown callee
            // would then prove the opposite of what it should.
            let Some(callee) = index_of.of(callee) else {
                scan.unresolved.push(CallEdge::Opaque);
                continue;
            };
            // `add_edge(caller, callee)` makes the caller a predecessor of
            // the callee, so `preds()` reads as "callers" and `succ()` as
            // "callees" without a second table.
            graph.add_edge(caller, callee)?;
        }
        if let Some(slot) = unresolved.get_mut(caller) {
            *slot = mem::take(&mut scan.unresolved);
        }
    }
    Ok(CallSites { graph, unresolved })
}

/// Collects the callees one body reaches.
struct EdgeScan<'a> {
    program: &'a HirProgram,
    ctors: &'a CtorIndex,
    traits: &'a TraitPolicy<'a>,
    /// A set, not a list: a body calling `g` fifty times contributes one
    /// edge, and `CfgGraph::add_edge` does not dedupe — fifty identical
    /// predecessors would be walked fifty times over by every fixpoint that
    /// reads this graph.
    callees: HashSet<FunctionId>,
    unresolved: Vec<CallEdge>,
}

impl EdgeScan<'_> {
    /// File one resolved site, expanding a vtable slot when the caller gave us
    /// the rows to expand it with.
    fn file(&mut self, edge: CallEdge) {
        if let Some(fid) = edge.callee() {
            self.callees.insert(fid);
            return;
        }
        if let CallEdge::TraitSlot {
            trait_id,
            method_index,
        } = edge
        {
            if let TraitPolicy::Expand(rows) = self.traits {
                if let Some(bodies) = rows.get(&trait_id) {
                    // Every body the slot can reach, because codegen emits a
                    // `switch` over exactly these rows keyed on the receiver's
                    // `__type_id`, whose default arm aborts. A receiver outside
                    // the set runs no body at all, so the set bounds what the
                    // site can reach.
                    let mut reached = false;
                    for row in bodies {
                        if let Some(&fid) = row.get(method_index as usize) {
                            self.callees.insert(fid);
                            reached = true;
                        }
                    }
                    // No row carries this slot: the table and the type checker
                    // disagree. Report it unresolved rather than let an empty
                    // expansion read as "reaches nothing", which would claim a
                    // proof the disagreement denies.
                    if reached {
                        return;
                    }
                }
            }
        }
        // Intrinsics enter no Axle body, so they are neither an edge nor an
        // unknown: lowering emits them inline.
        if !matches!(edge, CallEdge::Intrinsic) {
            self.unresolved.push(edge);
        }
    }
}

impl HirVisit for EdgeScan<'_> {
    fn visit_stmt(&mut self, s: &HirStmt) {
        // `super(args)` is the one constructor call that is neither a `Call`
        // expression nor an allocation: it is a statement, and the default
        // descent visits only its arguments. The base ctor it runs is already
        // resolved on the node, so the edge is read off `base_ctor`.
        //
        // A `None` reaches only a program sema already refused — a `super`
        // with no base, or no constructor up the base chain (E0040 / E0041).
        // It is still filed opaque rather than read as "no body runs": the
        // direction that widens every consumer if it ever arrives, and the
        // reading `hir_analyses::termination` takes of the same `None`.
        if let HirStmtKind::SuperCall(sc) = &s.kind {
            self.file(match sc.base_ctor {
                Some(fid) => CallEdge::Ctor(fid),
                None => CallEdge::Opaque,
            });
        }
        walk_hir_stmt(self, s);
    }

    fn visit_expr(&mut self, e: &HirExpr) {
        let edge = match &e.kind {
            HirExprKind::Call(c) => Some(resolve_target(self.program, self.ctors, &c.target)),
            // A `new T(..)` runs a constructor the expression walk sees as an
            // allocation, not as a call — the edge every hand-rolled collector
            // had to remember separately. `resolve_alloc` answers for all four
            // tiers and yields `None` for anything that is not an allocation.
            _ => resolve_alloc(self.program, self.ctors, e),
        };
        if let Some(edge) = edge {
            self.file(edge);
        }
        walk_hir_expr(self, e);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::analyze_code;

    fn build_opaque(src: &str) -> (HirProgram, CallSites) {
        let hir = analyze_code(src).expect("the guard program must compile");
        let sites = build(&hir, TraitPolicy::Opaque).expect("the graph must build");
        (hir, sites)
    }

    fn node(hir: &HirProgram, name: &str) -> usize {
        hir.functions
            .iter()
            .position(|f| f.name == name)
            .unwrap_or_else(|| panic!("the guard program declares no `{name}`"))
    }

    /// Both directions come off one table: `succ` answers "what does this
    /// call", `preds` answers "who calls this". Two passes were each building
    /// one of them separately.
    #[test]
    fn test_build_records_a_direct_call_in_both_directions() {
        let src = "fn callee() : void {}\nfn caller() : void { callee(); }\n";
        let (hir, sites) = build_opaque(src);
        let (c, k) = (node(&hir, "caller"), node(&hir, "callee"));

        assert!(sites.graph.succ()[c].contains(&k), "caller reaches callee");
        assert!(
            sites.graph.preds()[k].contains(&c),
            "callee is reached by caller"
        );
        assert!(sites.graph.succ()[k].is_empty(), "callee calls nothing");
    }

    /// A `new T(..)` runs a constructor the expression walk sees as an
    /// allocation, not a call — the edge every hand-rolled collector had to
    /// remember on its own.
    #[test]
    fn test_build_records_the_constructor_edge_of_an_allocation() {
        let src = "class Holder {
    n : i64;

    constructor(k : i64) {
        self.n = k;
    }
}
fn make() : void {
    let h = new Holder(3);
}
";
        let (hir, sites) = build_opaque(src);
        let make = node(&hir, "make");
        let ctor = node(&hir, "Holder::__ctor");
        assert!(
            sites.graph.succ()[make].contains(&ctor),
            "the allocation carries an edge to the constructor"
        );
    }

    /// `super(args)` runs the base constructor from a **statement**, so
    /// neither the `Call` arm nor the allocation probe sees it. The edge is
    /// read off the resolved `base_ctor`; without it a base ctor's throw,
    /// free or recursion is invisible to every consumer of the graph.
    #[test]
    fn test_build_records_the_base_ctor_edge_of_a_super_call() {
        let src = "class Base {
    n : i64;

    constructor(k : i64) {
        self.n = k;
    }
}
class Derived : Base {
    m : i64;

    constructor(k : i64) {
        super(k);
        self.m = k;
    }
}
";
        let (hir, sites) = build_opaque(src);
        let derived = node(&hir, "Derived::__ctor");
        let base = node(&hir, "Base::__ctor");
        assert!(
            sites.graph.succ()[derived].contains(&base),
            "the super call carries an edge to the base constructor"
        );
        assert!(
            sites.unresolved[derived].is_empty(),
            "a resolved super call leaves no unresolved site behind"
        );
    }

    /// A `super` whose base constructor is unnamed is filed opaque, never
    /// dropped. Sema refuses such a program before the graph is built (E0040 /
    /// E0041), so the node is unnamed here by hand: the edge scan must still
    /// widen rather than read the call as running no body.
    #[test]
    fn test_build_files_an_opaque_edge_for_an_unresolved_super_call() {
        let src = "class Base {
    n : i64;

    constructor(k : i64) {
        self.n = k;
    }
}
class Derived : Base {
    m : i64;

    constructor(k : i64) {
        super(k);
        self.m = k;
    }
}
";
        let mut hir = analyze_code(src).expect("the guard program must compile");
        let derived = node(&hir, "Derived::__ctor");
        let unnamed = hir.functions[derived]
            .body
            .stmts
            .iter_mut()
            .find_map(|s| match &mut s.kind {
                HirStmtKind::SuperCall(sc) => Some(sc),
                _ => None,
            })
            .expect("the derived constructor holds its `super` call");
        unnamed.base_ctor = None;
        let sites = build(&hir, TraitPolicy::Opaque).expect("the graph must build");
        assert!(
            sites.graph.succ()[derived].is_empty(),
            "an unnamed base ctor is no resolved edge"
        );
        assert!(
            sites.unresolved[derived]
                .iter()
                .any(|e| matches!(e, CallEdge::Opaque)),
            "and is filed as an unresolved site every consumer must widen on"
        );
    }

    /// An unresolved site is **reported**, not dropped. Five passes read a
    /// miss differently — `may_throw` as "may throw", `nofree` as "may free" —
    /// so the graph hands back why it missed instead of ruling on it.
    #[test]
    fn test_build_reports_an_unresolved_site_rather_than_dropping_it() {
        // A trait call under `Opaque`: the slot names a closed set of bodies
        // this caller holds no rows for.
        let src = "trait Speaker {
    fn speak(self) : i64;
}
class Dog : Speaker {
    fn speak(self) : i64 {
        return 1;
    }
}
fn ask(s : Speaker) : i64 {
    return s.speak();
}
";
        let (hir, sites) = build_opaque(src);
        let ask = node(&hir, "ask");
        assert!(
            sites.unresolved[ask]
                .iter()
                .any(|e| matches!(e, CallEdge::TraitSlot { .. })),
            "the vtable slot is reported: {:?}",
            sites.unresolved[ask]
        );
    }

    /// The same slot, with the rows in hand, becomes precise edges — which is
    /// what stops one trait call from marking a whole caller chain.
    #[test]
    fn test_build_expands_a_trait_slot_when_given_the_rows() {
        let src = "trait Speaker {
    fn speak(self) : i64;
}
class Dog : Speaker {
    fn speak(self) : i64 {
        return 1;
    }
}
fn ask(s : Speaker) : i64 {
    return s.speak();
}
";
        let hir = analyze_code(src).expect("the guard program must compile");
        let speak = hir
            .functions
            .iter()
            .position(|f| f.name.contains("speak"))
            .expect("the implementor's `speak` body");

        // The rows are this test's *premise*, not its subject: what is under
        // test is that `Expand` turns a slot into the edges a row names. Built
        // here rather than borrowed from the pass that computes them, so the
        // guard states the input it assumes instead of inheriting whatever that
        // pass happens to produce — one trait, one implementor, one method.
        let trait_id = hir
            .types
            .iter()
            .find(|(_, def)| def.name() == "Speaker")
            .map(|(id, _)| *id)
            .expect("the trait must be registered");
        let mut rows: HashMap<TypeId, Vec<Vec<FunctionId>>> = HashMap::new();
        rows.insert(trait_id, vec![vec![FunctionId::new(speak as u32)]]);
        let sites = build(&hir, TraitPolicy::Expand(&rows)).expect("the graph must build");

        let ask = node(&hir, "ask");
        assert!(
            sites.graph.succ()[ask].contains(&speak),
            "the slot expands to the one body it can reach"
        );
        assert!(
            !sites.unresolved[ask]
                .iter()
                .any(|e| matches!(e, CallEdge::TraitSlot { .. })),
            "an expanded slot is no longer unresolved"
        );
    }

    /// A body that calls nothing has no edges and nothing unresolved — the
    /// baseline a reader needs before trusting either list.
    #[test]
    fn test_build_of_a_leaf_body_records_nothing() {
        let (hir, sites) = build_opaque("fn leaf() : i64 { return 1; }\n");
        let leaf = node(&hir, "leaf");
        assert!(sites.graph.succ()[leaf].is_empty());
        assert!(sites.unresolved[leaf].is_empty());
    }

    /// One node per function, and the payload is the id — so a reader never
    /// keeps a parallel table to map a node back.
    #[test]
    fn test_build_carries_the_function_id_as_the_node_payload() {
        let (hir, sites) = build_opaque("fn a() : void {}\nfn b() : void { a(); }\n");
        assert_eq!(sites.graph.node_count(), hir.functions.len());
        for (i, f) in hir.functions.iter().enumerate() {
            assert_eq!(sites.graph.nodes()[i], f.id);
        }
    }
}
