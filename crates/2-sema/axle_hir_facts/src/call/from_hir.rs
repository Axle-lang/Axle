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
//! # Which calls are edges
//!
//! [`EdgeSemantics`] names the relation the caller wants: every body it can
//! reach, or only the bodies that run on its own frame.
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

use axle_hir::query::exception_coverage::caught_here;
use axle_hir::suspension::SuspensionKind;
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{
    FunctionId, HirCallTarget, HirExpr, HirExprKind, HirFunctionKind, HirProgram, HirStmt,
    HirStmtKind, TypeId,
};

use axle_sema_kernel::graph::cfg::{CfgError, CfgGraph};

use super::edge::CallEdge;
use super::resolve::{
    resolve_alloc, resolve_cleanup_expr, resolve_cleanup_stmt, resolve_target, CtorIndex,
    DtorIndex, FunctionIndex,
};

/// Whether a `throw` of `class` is answered by one of the `catch` frames the
/// statement sits inside.
///
/// The `throw` side of the question [`EdgeScan::note_site`] asks of a callee's
/// `!` set, read off the **same** frames: a `try` the body writes around its
/// own `throw` leaves nothing behind, and the two halves of one body cannot
/// disagree about what it answers for. Polymorphic in the same direction — an
/// ancestor in a frame covers a descendant throw, never the converse.
///
/// A `throw` naming no class cannot be covered: no frame can be shown to hold a
/// class the program did not resolve.
fn throw_is_covered(program: &HirProgram, class: TypeId, frames: &[HashSet<TypeId>]) -> bool {
    frames
        .iter()
        .any(|frame| program.base_chain(class).any(|id| frame.contains(&id)))
}

/// How a vtable slot is treated.
#[derive(Debug)]
pub enum TraitPolicy<'a> {
    /// The caller holds no dispatch rows: a slot is reported unresolved.
    Opaque,
    /// The caller holds the rows, keyed by trait: a slot becomes a precise
    /// edge to every body it can reach.
    Expand(&'a HashMap<TypeId, Vec<Vec<FunctionId>>>),
}

/// Which calls the caller wants to see as an edge.
///
/// The graph answers "who reaches whom", and the relation that matters depends
/// on what the fact is about: a whole-program fact (may this throw? may this
/// free?) follows every site, while "does the **caller's own frame** reach a
/// suspension" is about where a body runs, and two shapes do not run on the
/// caller's frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EdgeSemantics {
    /// Every site is an edge to its callee, wherever the call is written.
    EverySite,
    /// Only the sites whose callee runs on the caller's own frame.
    ///
    /// Not a `spawn`'s target, which gets a frame of its own, nor an
    /// `async fn`, whose call mints a machine that runs elsewhere. A `spawn`'s
    /// **arguments** are evaluated here before the hand-off, so they are walked.
    ///
    /// The destructors and native releases a compiler-inserted teardown runs
    /// are edges here too: they execute on the frame holding the cleanup.
    CallerFrameOnly,
}

/// Whether a resolved callee's body runs on the frame that reaches it.
///
/// The relation [`EdgeSemantics`] draws, exposed so a **per-site reader** and
/// [`build`]'s `EdgeScan` answer it alike: under `CallerFrameOnly` an
/// `async fn` body runs on its machine's frame, not the caller's. A reader
/// that skipped this would refuse the very shape E0767's hint prescribes
/// (`declare it async fn and await it`).
pub fn shares_caller_frame(
    program: &HirProgram,
    semantics: EdgeSemantics,
    fid: FunctionId,
) -> bool {
    match semantics {
        EdgeSemantics::EverySite => true,
        EdgeSemantics::CallerFrameOnly => !program.try_function(fid).is_some_and(|f| f.is_async),
    }
}

/// What one build produces: the graph, what it could not resolve, the
/// per-site taint relation, and the constructor index it resolved through.
///
/// Plain fields, deliberately without accessors — a method here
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
    /// Per caller node, the callees it reaches at a site that does **not**
    /// catch what they declare.
    ///
    /// The graph's edges answer "does this body reach `g`"; this answers "can
    /// what `g` raises get out of this body where it calls it", which is the
    /// relation a taint travels along and the reason a `try` that handles a
    /// callee's whole `!` set leaves its caller clean.
    pub tainting: Vec<HashSet<FunctionId>>,
    /// Per caller node, the callees **a** site of which catches what they
    /// declare.
    ///
    /// The complement of `tainting`, and read with it: a consumer must still
    /// ask one more question before treating such a site as harmless, because a
    /// declaration names what the callee raises *through the checked channel*,
    /// and a verb that raises outside it (a refused `spawn`, a `Thread.join`
    /// re-stash, a site the resolver could not name) is not something a `catch`
    /// can have covered. A callee reached at both a covered and an uncovered
    /// site lands in both sets, which reads correctly: the uncovered one taints.
    pub covered: Vec<HashSet<FunctionId>>,
    /// Per caller node, the class of each `throw` its body can actually **let
    /// out** — the ones no enclosing `catch` answers, `None` for a statement
    /// naming no class.
    ///
    /// The `throw` half of what `tainting` carries for sites, and the same
    /// question: a body that raises inside its own `try` has already answered
    /// for that class, and reading the statement alone would charge the body —
    /// and, through it, every caller — for an exception that never leaves.
    pub escaping_throws: Vec<Vec<Option<TypeId>>>,
    /// The class → constructor index the edges were resolved through, handed
    /// on so a per-site reader resolves `new T(...)` by the same one.
    pub ctors: CtorIndex,
    /// The class → destructor index the cleanup edges were resolved through,
    /// handed on for the same reason as `ctors`.
    pub dtors: DtorIndex,
}

/// Build the direct-call graph over resolved bodies, one walk per body.
///
/// Node `i` is `program.functions[i]` and carries its `FunctionId` as payload,
/// so there is no adjacency list and parallel id vector to keep aligned.
/// `semantics` names the relation the caller wants — see [`EdgeSemantics`].
///
/// # Errors
/// [`CfgError`] when an edge names a node outside the graph. It cannot happen —
///   every index comes from the table that pushed the nodes — but it is
/// propagated rather than swallowed: a dropped edge is a call the fixpoints
/// never learn about, and *that* is silent. `may_throw` would stop tainting
/// through it; `nofree` would call a freeing callee clean. The failure a
/// default would hide is worse than the one it avoids.
pub fn build(
    program: &HirProgram,
    semantics: EdgeSemantics,
    traits: TraitPolicy<'_>,
) -> Result<CallSites, CfgError> {
    let mut graph = CfgGraph::new();
    for f in &program.functions {
        graph.push(f.id, &[])?;
    }

    let index_of = FunctionIndex::new(program);

    let ctors = CtorIndex::build_with(program, &index_of);
    let dtors = DtorIndex::build(program);
    let mut unresolved: Vec<Vec<CallEdge>> = vec![Vec::new(); program.functions.len()];
    let mut tainting: Vec<HashSet<FunctionId>> = vec![HashSet::new(); program.functions.len()];
    let mut covered: Vec<HashSet<FunctionId>> = vec![HashSet::new(); program.functions.len()];
    let mut escaping_throws: Vec<Vec<Option<TypeId>>> = vec![Vec::new(); program.functions.len()];
    for (caller, f) in program.functions.iter().enumerate() {
        let mut scan = EdgeScan {
            program,
            semantics,
            ctors: &ctors,
            dtors: &dtors,
            traits: &traits,
            class: if let HirFunctionKind::Constructor { class, .. } = f.kind {
                Some(class)
            } else {
                None
            },
            callees: HashSet::new(),
            unresolved: Vec::new(),
            frames: Vec::new(),
            tainting: HashSet::new(),
            covered: HashSet::new(),
            escaping_throws: Vec::new(),
        };
        walk_hir_block(&mut scan, &f.body);
        for callee in mem::take(&mut scan.callees) {
            // A callee the table cannot situate is opaque *to this graph*:
            // reported, not dropped. Dropping it would read as "calls
            // nothing", and a pass whose verdict turns on an unknown callee
            // would then prove the opposite of what it should.
            let Some(callee) = index_of.of(callee) else {
                scan.unresolved.push(CallEdge::Opaque { fn_abi: None });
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
        if let Some(slot) = tainting.get_mut(caller) {
            *slot = mem::take(&mut scan.tainting);
        }
        if let Some(slot) = covered.get_mut(caller) {
            *slot = mem::take(&mut scan.covered);
        }
        if let Some(slot) = escaping_throws.get_mut(caller) {
            *slot = mem::take(&mut scan.escaping_throws);
        }
    }
    Ok(CallSites {
        graph,
        unresolved,
        tainting,
        covered,
        escaping_throws,
        ctors,
        dtors,
    })
}

/// Collects the callees one body reaches.
struct EdgeScan<'a> {
    program: &'a HirProgram,
    semantics: EdgeSemantics,
    ctors: &'a CtorIndex,
    dtors: &'a DtorIndex,
    traits: &'a TraitPolicy<'a>,
    /// The class whose constructor this body is, when it is one — where a
    /// `super(...)` looks for the base constructor it runs.
    class: Option<TypeId>,
    /// A set, not a list: a body calling `g` fifty times contributes one
    /// edge, and `CfgGraph::add_edge` does not dedupe — fifty identical
    /// predecessors would be walked fifty times over by every fixpoint that
    /// reads this graph.
    callees: HashSet<FunctionId>,
    unresolved: Vec<CallEdge>,
    /// The `catch` frames the cursor sits inside, innermost last — the
    /// clauses that cover a site written in the `try` body they belong to.
    /// Maintained exactly as `exception_check` maintains its own, so a
    /// coverage verdict here and a charge there cannot disagree.
    frames: Vec<HashSet<TypeId>>,
    /// The callees reached at a site that does not catch what they declare —
    /// the relation a taint travels along, kept apart from `callees` (the
    /// graph's edges) because the two answer different questions.
    tainting: HashSet<FunctionId>,
    /// The callees reached at a site that does catch it.
    covered: HashSet<FunctionId>,
    /// The classes this body's own `throw`s can let out — see
    /// [`CallSites::escaping_throws`].
    escaping_throws: Vec<Option<TypeId>>,
}

impl EdgeScan<'_> {
    /// Whether any class above this constructor's class registers a
    /// constructor — `false` for a body that is no constructor, which has no
    /// `super(...)` to ask about.
    fn base_chain_runs_a_ctor(&self) -> bool {
        let mut base = self.class.and_then(|class| self.program.class_base(class));
        while let Some(class) = base {
            if self.ctors.get(class).is_some() {
                return true;
            }
            base = self.program.class_base(class);
        }
        false
    }

    /// Whether a compiler-inserted teardown is an edge of this graph.
    ///
    /// Only for `CallerFrameOnly`: the destructor runs on the frame that holds
    /// the cleanup, which is the relation that semantics draws. `EverySite` is
    /// shared with `may_throw` and `nofree`, whose verdicts an added edge would
    /// move.
    fn files_cleanup_edges(&self) -> bool {
        self.semantics == EdgeSemantics::CallerFrameOnly
    }

    /// The graph's own reading of [`shares_caller_frame`].
    fn runs_on_this_frame(&self, fid: FunctionId) -> bool {
        shares_caller_frame(self.program, self.semantics, fid)
    }

    /// Walk a `spawn`'s target for what it evaluates **here**, filing no edge
    /// for the target call itself — whatever shape that target has.
    ///
    /// The exemption is **positional**, never a form: whatever the target's
    /// shape — a call, `spawn new T()` — the spawning frame still evaluates
    /// what it hands over (arguments, ctor arguments, an indirect callee), and
    /// nothing else. A target of another shape is walked whole, which keeps a
    /// call rather than dropping one.
    fn walk_spawn_target(&mut self, target: &HirExpr) {
        // Visiting the allocation node itself would file the ctor edge.
        if let Some(args) = target.allocation_args() {
            for arg in args {
                walk_hir_expr(self, arg);
            }
            return;
        }
        let HirExprKind::Call(c) = &target.kind else {
            walk_hir_expr(self, target);
            return;
        };
        if let HirCallTarget::Indirect(callee) = &c.target {
            walk_hir_expr(self, callee);
        }
        for arg in &c.args {
            walk_hir_expr(self, arg);
        }
    }

    /// File one resolved site, expanding a vtable slot when the caller gave us
    /// the rows to expand it with.
    fn file(&mut self, edge: CallEdge) {
        if let Some(fid) = edge.callee() {
            self.note_site(fid);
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
                            self.note_site(fid);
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

    /// Record one resolved site: the callee as an edge, and — when the
    /// exceptions it declares are not all caught where the call is written —
    /// as a taint its caller has to answer for.
    fn note_site(&mut self, fid: FunctionId) {
        if !self.runs_on_this_frame(fid) {
            return;
        }
        let covered = self
            .program
            .try_function(fid)
            .is_some_and(|f| caught_here(self.program, &f.throws, &self.frames));
        self.callees.insert(fid);
        if covered {
            self.covered.insert(fid);
        } else {
            self.tainting.insert(fid);
        }
    }
}

impl HirVisit for EdgeScan<'_> {
    fn visit_stmt(&mut self, s: &HirStmt) {
        // A `throw` is a raise of this body, like a call is — and it is read
        // through the frames below for the same reason a site is: one this
        // body's own `try` answers never leaves it.
        if let HirStmtKind::Throw(t) = &s.kind {
            if !t
                .thrown_class
                .is_some_and(|class| throw_is_covered(self.program, class, &self.frames))
            {
                self.escaping_throws.push(t.thrown_class);
            }
        }
        // The `try` body runs inside its clauses; its handlers do not — a
        // throw inside `catch e : IOException` leaves past the clause that
        // caught it, not back into it — so the frame is pushed, popped before
        // the handlers, and the descent is by hand for exactly that order.
        if let HirStmtKind::TryCatch(tc) = &s.kind {
            let caught: HashSet<TypeId> = tc
                .catches
                .iter()
                .flat_map(|c| &c.exception_types)
                .filter_map(|ty| ty.peel_class_id())
                .collect();
            self.frames.push(caught);
            walk_hir_block(self, &tc.try_block);
            self.frames.pop();
            for c in &tc.catches {
                walk_hir_block(self, &c.body);
            }
            if let Some(finally_block) = &tc.finally_block {
                walk_hir_block(self, finally_block);
            }
            return;
        }
        // `super(args)` is the one constructor call that is neither a `Call`
        // expression nor an allocation: it is a statement, and the default
        // descent visits only its arguments. The base ctor it runs is already
        // resolved on the node, so the edge is read off `base_ctor`. A `None`
        // under a chain holding a ctor still runs one (codegen falls back to
        // the base's), so it is filed opaque, as `termination` reads it.
        if let HirStmtKind::SuperCall(sc) = &s.kind {
            match sc.base_ctor {
                Some(fid) => self.file(CallEdge::Ctor(fid)),
                None if self.base_chain_runs_a_ctor() => {
                    self.file(CallEdge::Opaque { fn_abi: None })
                }
                None => {}
            }
        }
        if self.files_cleanup_edges() {
            if let Some(fid) = resolve_cleanup_stmt(self.dtors, &s.kind) {
                self.file(CallEdge::Body(fid));
            }
        }
        walk_hir_stmt(self, s);
    }

    fn visit_expr(&mut self, e: &HirExpr) {
        // No default descent: it would reach the spawn's target and file it.
        if let HirExprKind::Spawn(s) = &e.kind {
            if self.semantics == EdgeSemantics::CallerFrameOnly {
                self.walk_spawn_target(&s.call);
                return;
            }
        }
        // An `async { }` is another body with a frame of its own, none of which
        // runs here — the cut the suspension seed makes at the same node.
        if self.semantics == EdgeSemantics::CallerFrameOnly
            && e.suspension_point() == SuspensionKind::IsAnotherBody
        {
            return;
        }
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
        if self.files_cleanup_edges() {
            if let Some(fid) = resolve_cleanup_expr(self.dtors, &e.kind) {
                self.file(CallEdge::Body(fid));
            }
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
        let sites = build(&hir, EdgeSemantics::EverySite, TraitPolicy::Opaque)
            .expect("the graph must build");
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

    /// A base chain that *has* a constructor but the call
    /// names none — the edge a consumer must widen on, because the body it
    /// runs is real and merely unresolved here.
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
        let sites = build(&hir, EdgeSemantics::EverySite, TraitPolicy::Opaque)
            .expect("the graph must build");
        assert!(
            sites.graph.succ()[derived].is_empty(),
            "an unnamed base ctor is no resolved edge"
        );
        assert!(
            sites.unresolved[derived]
                .iter()
                .any(|e| matches!(e, CallEdge::Opaque { .. })),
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
        let sites = build(&hir, EdgeSemantics::EverySite, TraitPolicy::Expand(&rows))
            .expect("the graph must build");

        let ask = node(&hir, "ask");
        assert!(
            sites.graph.succ()[ask].contains(&speak),
            "the slot expands to the one body it can reach"
        );
        assert!(
            !sites.unresolved[ask]
                .iter()
                .any(|e| matches!(e, CallEdge::TraitSlot { .. })),
            "an expanded slot must leave no TraitSlot unresolved"
        );
    }

    /// The destructor a scope exit runs is an edge only for the relation that
    /// asks where a body runs: `EverySite` serves `may_throw` and `nofree`,
    /// whose verdicts it must not move.
    #[test]
    fn test_build_files_a_scope_exit_destructor_only_under_caller_frame_semantics() {
        let src = "class Guard {
    pub(file) n : i64;

    constructor() {
        self.n = 0;
    }

    drop() {
        self.n = 1;
    }
}
fn scoped() : i64 {
    let g : Guard = new Guard();
    return g.n;
}
";
        let hir = analyze_code(src).expect("the guard program must compile");
        let scoped = node(&hir, "scoped");
        let dtor = node(&hir, "Guard::__dtor");
        let frame = build(&hir, EdgeSemantics::CallerFrameOnly, TraitPolicy::Opaque)
            .expect("the graph must build");
        assert!(
            frame.graph.succ()[scoped].contains(&dtor),
            "the teardown runs the destructor on this frame"
        );
        let every = build(&hir, EdgeSemantics::EverySite, TraitPolicy::Opaque)
            .expect("the graph must build");
        assert!(
            !every.graph.succ()[scoped].contains(&dtor),
            "the every-site relation reads call expressions only"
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
