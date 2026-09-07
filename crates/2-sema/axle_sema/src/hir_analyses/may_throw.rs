//! `may_throw` set computation — populates
//! [`HirProgram::may_throw`] after structural passes finish.
//!
//! The set is the fixpoint over the call graph of:
//!
//! - functions declaring at least one `throws T` clause,
//! - functions whose body contains a `HirStmtKind::Throw`,
//! - functions whose body contains a call (or expression call) to a
//!   target already in the set.
//!
//! Any `FunctionId` **not** in the resulting set is proven to never
//! propagate an exception — codegen's
//! `emit_post_call_unwind_check` skips the `axle_has_exception`
//! check for such callees, eliminating the per-call overhead in the
//! common case (arithmetic helpers, accessors, pure utilities).
//!
//! `extern "C"` functions are classified by their **declared `throws`
//! clause**, not assumed-worst. An extern "C" fn's body is opaque Rust,
//! but the `.axle` `extern "C" fn` declaration's `throws` list is the
//! FFI contract: the `#[axle_native]` impl is written against it and
//! `axle_stdlib/build.rs` enforces the `.axle` ↔ native pairing. So
//! an extern "C" fn with an empty `throws` is trusted exactly like an
//! Axle fn with an empty `throws` — it cannot propagate an Axle
//! exception. Native fns that *do* throw are seeded via the same
//! `!f.throws.is_empty()` predicate as everything else. This lets
//! codegen skip the `axle_has_exception` poll after non-throwing
//! stdlib calls (`HashMap.put` / `containsKey` / `size` / …) — ~2
//! redundant polls per iteration in collection-heavy loops.
//!
//! Conservative members (always added):
//!
//! - Builtins, runtime calls, lambdas, imports — these go through
//!   call paths that don't pass via `lower_llvm_call`, so they
//!   aren't relevant for the polling skip.
//!
//! Algorithmic shape: `O(N + E)` where `N` is the function count and
//! `E` the call-graph edge count. A single body walk per function
//! collects (a) the seed predicate (`throws T` / direct throw /
//! unresolved method or ctor) and (b) the set of statically
//! known callees. The fixpoint is then propagated via a worklist on
//! the *inverse* call graph (callers of a freshly-tainted function
//! become candidates) — each function id enters the worklist at most
//! once. The single body walk keeps the fixpoint propagating only
//! predicate implications, never re-walking a body (which would be
//! `O(N · D)` in the call-graph depth, quadratic on the stdlib).

use std::collections::{HashMap, HashSet};

use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{FunctionId, HirExpr, HirExprKind, HirProgram, HirStmt, HirStmtKind, TypeId};
use axle_sema_kernel::dataflow;

use crate::hir_analyses::trait_dispatch_rows::build_table;
use axle_hir_facts::call::edge::CallEdge;
use axle_hir_facts::call::from_hir::{self, TraitPolicy};

/// Populate `program.may_throw` with every function id whose body
/// can possibly propagate an exception. Idempotent — call once
/// after `slot_class::run`.
pub(crate) fn compute(program: &mut HirProgram) {
    // The dispatch rows, as a value. `program.trait_dispatch_rows` is not
    // filled until its own pass, far later in the schedule, so the table is
    // derived here from the same pure builder rather than read — see
    // `trait_dispatch_rows::build_table` for why it must be that builder and
    // not a second copy of the resolution.
    //
    // Re-keyed by trait: the table is keyed `(trait, class)`, so answering
    // "every body this trait's slot `i` can reach" from it means a full scan
    // once per trait call site. The scan is done once, here.
    let mut rows_by_trait: HashMap<TypeId, Vec<Vec<FunctionId>>> = HashMap::new();
    for ((trait_id, _class), row) in build_table(program) {
        rows_by_trait.entry(trait_id).or_default().push(row);
    }

    // One shared build: the resolved edges, and the sites that did not
    // resolve. The slots expand here because this pass holds the rows — a
    // trait call reaches a closed set of bodies, and taking every edge is what
    // stops one trait call from marking its whole caller chain as throwing.
    let sites = match from_hir::build(program, TraitPolicy::Expand(&rows_by_trait)) {
        Ok(sites) => sites,
        Err(_) => {
            // No edge is trustworthy, so nothing may be proven clean — and
            // **returning is not that**. The set is read by a bare `contains`
            // with no "did the analysis run" guard, so leaving it empty says
            // "no function throws": codegen then skips the `axle_has_exception`
            // poll after every call, and `return_attrs` stamps `nonnull` on
            // functions that return `undef` on their unwind path.
            //
            // Every function is marked instead. That costs a redundant poll at
            // every call site, which is the direction a lost graph must fail
            // in.
            let all: HashSet<FunctionId> = program.functions.iter().map(|f| f.id).collect();
            for f in program.functions.iter_mut() {
                f.may_throw = true;
            }
            program.may_throw = all;
            return;
        }
    };

    let mut seeds: Vec<u32> = Vec::new();
    for (node, f) in program.functions.iter().enumerate() {
        // A body-local taint, which no edge carries: `throw` in the body,
        // and `await` / `.timeout(ms)` — an awaited coroutine re-raises its
        // body's pending exception on the awaiting thread, so the caller must
        // poll whatever the awaited fn's own `throws` says.
        let mut local = LocalThrow::default();
        walk_hir_block(&mut local, &f.body);

        // `extern "C"` fns are NOT auto-seeded: their declared `throws` clause
        // is the FFI contract (see module docs), so `!f.throws.is_empty()`
        // classifies them just like Axle fns.
        // A row this pass cannot read is a row of call sites it has not
        // classified, which is the same thing an unclassified site is: a
        // taint. `map_or(true, …)` rather than `is_some_and`, because
        // answering `false` there would say "this function has no unresolved
        // call sites" about a lookup that failed. The rows are sized
        // `program.functions.len()` and `node` enumerates that same vector, so
        // the miss is unreachable — and the default still has to name the
        // direction it would take, since the two are not equally wrong.
        let unresolved_taints = sites
            .unresolved
            .get(node)
            .is_none_or(|edges| edges.iter().any(taints));
        if !f.throws.is_empty() || local.saw_throw || unresolved_taints {
            seeds.push(node as u32);
        }
    }

    // Worklist propagation along the inverse (caller) edges: a taint at `g`
    // flows to everything that reaches `g`. The kernel owns the worklist; the
    // seeds and the edge relation are the policy.
    //
    // Node **positions** throughout, never `FunctionId.0`. `preds()` is indexed
    // by position and the two numbering systems coincide only because ids are
    // minted densely; mixing them costs no panic — both numbers are in range —
    // and carries a taint to whichever function happens to sit at that row. The
    // ids come back once, at the end, off the payloads.
    let callers = sites.graph.preds();
    let tainted = dataflow::propagate(seeds, |g| {
        callers
            .get(g as usize)
            .map_or(&[][..], |c| c.as_slice())
            .iter()
            .map(|&n| n as u32)
            .collect::<Vec<_>>()
    });
    let set: HashSet<FunctionId> = tainted
        .iter()
        .filter_map(|&n| sites.graph.nodes().get(n as usize).copied())
        .collect();

    // Mirror the result onto each `HirFunction.may_throw` flag and
    // write the canonical `HashSet` in the same loop so the two stay in
    // lockstep (single writer). The `HashSet` is the table every
    // operational consumer reads (codegen's `callee_may_throw` /
    // `call_effects`); the per-function `bool` feeds only the HIR debug
    // dump. Both are populated here and nowhere else.
    for f in program.functions.iter_mut() {
        f.may_throw = set.contains(&f.id);
    }
    program.may_throw = set;
}

/// The taints a body carries on its own, independent of who it calls.
///
/// `throw` is one. `await` / `.timeout(ms)` are the other: an awaited
/// coroutine re-raises its body's pending exception on the awaiting thread and
/// a timeout raises `TimeoutException`, so the awaiting function must emit its
/// post-call poll whatever the awaited function's own `throws` says.
#[derive(Default)]
struct LocalThrow {
    saw_throw: bool,
}

impl HirVisit for LocalThrow {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if matches!(stmt.kind, HirStmtKind::Throw(_)) {
            self.saw_throw = true;
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if matches!(
            expr.kind,
            HirExprKind::Await(_) | HirExprKind::AwaitTimeout(_)
        ) {
            self.saw_throw = true;
        }
        walk_hir_expr(self, expr);
    }
}

/// Does an unresolved site taint its caller?
///
/// Yes for everything the resolver could not name — a body it cannot see may
/// throw, and reading silence as "clean" is what skips a live poll. The one
/// exception is a stdlib handle class' constructor: its ctor is the
/// synthesised FFI `_new()`, registered under the mangled symbol rather than
/// `ctor_of`, so it misses the index by construction. It is trusted exactly
/// as far as its declared error set goes — the edge carries that set's
/// emptiness off the synthesised ctor, so a handle `_new` declaring
/// `throws` taints like any other throwing constructor, and only a
/// `throws`-free one is exempt. Tainting the exempt case would make every
/// `new HashMap()` emit a dead exception poll in its caller.
fn taints(edge: &CallEdge) -> bool {
    !matches!(
        edge,
        CallEdge::UnresolvedCtor {
            stdlib_handle: true,
            handle_ctor_throws: false,
            ..
        }
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::naming::ctor_of;
    use axle_hir::{
        HirBlock, HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirFunction, HirNodeId,
        HirProgram, HirStmt, HirStmtKind, HirType, HirTypeDef,
    };

    fn dummy_fn(name: &str, body: HirBlock, throws: Vec<HirType>) -> HirFunction {
        HirFunction {
            name: name.into(),
            body,
            throws,
            span: Span::dummy(),
            ..Default::default()
        }
    }

    fn empty_block() -> HirBlock {
        HirBlock::new(vec![], Span::dummy())
    }

    #[test]
    fn pure_function_is_not_in_set() {
        let mut p = HirProgram::new();
        p.push_function(dummy_fn("pure", empty_block(), vec![]));
        compute(&mut p);
        assert!(p.may_throw.is_empty());
    }

    #[test]
    fn function_declaring_throws_is_in_set() {
        let mut p = HirProgram::new();
        p.push_function(dummy_fn(
            "throwy",
            empty_block(),
            vec![HirType::User(axle_hir::TypeId::new(1))],
        ));
        compute(&mut p);
        assert_eq!(p.may_throw.len(), 1);
    }

    #[test]
    fn function_with_direct_throw_is_in_set() {
        let mut p = HirProgram::new();
        let throw_expr = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Unit,
            HirExprKind::IntLiteral(0),
        );
        let body = HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Throw(axle_hir::HirThrowStmt {
                    value: throw_expr,
                    thrown_class: None,
                }),
                Span::dummy(),
            )],
            Span::dummy(),
        );
        p.push_function(dummy_fn("direct_throw", body, vec![]));
        compute(&mut p);
        assert_eq!(p.may_throw.len(), 1);
    }

    #[test]
    fn function_calling_throwing_target_is_in_set() {
        let mut p = HirProgram::new();
        // f0 throws (declared)
        let f0_id = p.push_function(dummy_fn(
            "throwy",
            empty_block(),
            vec![HirType::User(axle_hir::TypeId::new(1))],
        ));
        // f1 calls f0
        let call_expr = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Unit,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(f0_id),
                args: vec![],
                callee_span: Span::dummy(),
                effect: Default::default(),
            }),
        );
        let body = HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Expression(call_expr),
                Span::dummy(),
            )],
            Span::dummy(),
        );
        p.push_function(dummy_fn("caller", body, vec![]));

        compute(&mut p);
        assert_eq!(p.may_throw.len(), 2, "caller should also be in set");
    }

    #[test]
    fn native_function_with_empty_throws_is_not_in_set() {
        // An extern "C" fn's declared `throws` clause is its FFI contract.
        // Empty `throws` ⇒ trusted not to propagate an exception,
        // exactly like an Axle fn with empty `throws`.
        let mut p = HirProgram::new();
        let mut f = dummy_fn("ffi_pure", empty_block(), vec![]);
        f.is_native = true;
        p.push_function(f);
        compute(&mut p);
        assert!(p.may_throw.is_empty());
    }

    #[test]
    fn native_function_declaring_throws_is_in_set() {
        let mut p = HirProgram::new();
        let mut f = dummy_fn(
            "ffi_throwy",
            empty_block(),
            vec![HirType::User(axle_hir::TypeId::new(1))],
        );
        f.is_native = true;
        p.push_function(f);
        compute(&mut p);
        assert_eq!(p.may_throw.len(), 1);
    }

    /// An `Import` target is an unresolved cross-module callee whose
    /// throws-behaviour is unknown to this positional scan, so the
    /// calling function is tainted conservatively (may_throw = true) —
    /// otherwise the caller would skip its post-call unwind poll and an
    /// exception could silently cross the import call unhandled.
    #[test]
    fn function_calling_import_target_is_in_set() {
        let mut p = HirProgram::new();
        let call_expr = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Unit,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Import(axle_hir::ImportId::new(0)),
                args: vec![],
                callee_span: Span::dummy(),
                effect: Default::default(),
            }),
        );
        let body = HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Expression(call_expr),
                Span::dummy(),
            )],
            Span::dummy(),
        );
        p.push_function(dummy_fn("calls_import", body, vec![]));
        compute(&mut p);
        assert_eq!(
            p.may_throw.len(),
            1,
            "an import call taints its caller conservatively"
        );
    }

    /// A `Lambda` target has an opaque body this positional scan cannot
    /// inspect, so — like `Import` — the caller is tainted conservatively
    /// rather than assumed non-throwing.
    #[test]
    fn function_calling_lambda_target_is_in_set() {
        let mut p = HirProgram::new();
        let call_expr = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Unit,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Indirect(Box::new(HirExpr::new(
                    HirNodeId::new(0),
                    Span::dummy(),
                    HirType::Unit,
                    HirExprKind::Local(axle_hir::LocalId::new(0)),
                ))),
                args: vec![],
                callee_span: Span::dummy(),
                effect: Default::default(),
            }),
        );
        let body = HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Expression(call_expr),
                Span::dummy(),
            )],
            Span::dummy(),
        );
        p.push_function(dummy_fn("calls_lambda", body, vec![]));
        compute(&mut p);
        assert_eq!(
            p.may_throw.len(),
            1,
            "a lambda call taints its caller conservatively"
        );
    }

    /// Register class `name` and its constructor; the ctor declares
    /// `throws` iff `ctor_throws` is non-empty. Returns the class `TypeId`,
    /// so a fixture can build a `new <name>()` alloc against it, and the
    /// ctor's `FunctionId`, so a fixture can `super(...)` into it without
    /// guessing the id the push minted.
    fn push_class_with_ctor(
        p: &mut HirProgram,
        name: &str,
        ctor_throws: Vec<HirType>,
    ) -> (axle_hir::TypeId, FunctionId) {
        let class_id = p.push_type(class_def(name));
        let ctor_id = p.push_function(dummy_fn(&ctor_of(name), empty_block(), ctor_throws));
        (class_id, ctor_id)
    }

    fn class_def(name: &str) -> HirTypeDef {
        HirTypeDef::Class {
            name: name.into(),
            base: None,
            traits: Vec::new(),
            fields: Vec::new(),
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: Span::dummy(),
            facts: Default::default(),
        }
    }

    /// Register a stdlib **handle** class the way `stdlib_class::synthesize`
    /// does: its ctor is the native `_new` shim under the mangled symbol
    /// (never `ctor_of`, so the ctor index misses it) and is nominated in
    /// the class facts as `handle_ctor`. The shim declares `throws` iff
    /// `new_throws` is non-empty.
    fn push_handle_class(
        p: &mut HirProgram,
        name: &str,
        new_throws: Vec<HirType>,
    ) -> axle_hir::TypeId {
        let class_id = p.push_type(class_def(name));
        p.add_stdlib_handle_class(class_id);
        let symbol = format!("__axle_stdlib_io_{name}_new");
        let mut new_fn = dummy_fn(&symbol, empty_block(), new_throws);
        new_fn.is_native = true;
        let new_fid = p.push_function(new_fn);
        if let Some(facts) = p.types_def_mut(class_id).and_then(|d| d.class_facts_mut()) {
            facts.handle_ctor = Some(new_fid);
        }
        class_id
    }

    /// Build a function whose body is a single `new <class>()` heap
    /// allocation expression — the surface form for a constructor call.
    fn alloc_fn(name: &str, class: axle_hir::TypeId) -> HirFunction {
        let alloc_expr = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::User(class),
            HirExprKind::HeapAlloc(axle_hir::HirAllocation {
                escape: Default::default(),
                ctor: Default::default(),
                ty: class,
                args: vec![],
                strategy: Default::default(),
                unwind: Default::default(),
            }),
        );
        let body = HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Expression(alloc_expr),
                Span::dummy(),
            )],
            Span::dummy(),
        );
        dummy_fn(name, body, vec![])
    }

    /// A function whose body allocates a class with a throwing ctor must
    /// be tainted `may_throw`, even though it has no direct `throw`, no
    /// `throws` clause, and no `Call` — the `new Foo()` alloc is the
    /// call edge to the throwing constructor.
    #[test]
    fn function_allocating_throwing_ctor_is_in_set() {
        let mut p = HirProgram::new();
        let (foo, _) = push_class_with_ctor(
            &mut p,
            "Foo",
            vec![HirType::User(axle_hir::TypeId::new(99))],
        );
        let make_id = p.push_function(alloc_fn("make", foo));
        compute(&mut p);
        assert!(
            p.may_throw.contains(&make_id),
            "allocating a throwing ctor must taint the caller"
        );
    }

    /// A function allocating a class whose ctor never throws stays out
    /// of the set — the alloc edge propagates the ctor's verdict, not a
    /// blanket taint, so no dead post-call poll is forced on callers.
    #[test]
    fn function_allocating_nonthrowing_ctor_is_not_in_set() {
        let mut p = HirProgram::new();
        let (foo, _) = push_class_with_ctor(&mut p, "Foo", vec![]);
        let make_id = p.push_function(alloc_fn("make", foo));
        compute(&mut p);
        assert!(
            !p.may_throw.contains(&make_id),
            "a non-throwing ctor must not taint the caller"
        );
    }

    /// A handle class's `_new` misses the ctor index by construction, and
    /// the miss is exempt from tainting only while the shim declares no
    /// `throws`. One that does must taint its allocating caller like any
    /// other throwing constructor — otherwise `new File(path)` would skip
    /// its poll and the shim's exception would be swallowed.
    #[test]
    fn test_may_throw_handle_class_with_throwing_new_taints_the_allocator() {
        let mut p = HirProgram::new();
        let file = push_handle_class(
            &mut p,
            "File",
            vec![HirType::User(axle_hir::TypeId::new(99))],
        );
        let make_id = p.push_function(alloc_fn("make", file));
        compute(&mut p);
        assert!(
            p.may_throw.contains(&make_id),
            "a handle `_new` declaring throws must taint the caller"
        );
    }

    /// The exemption itself: a handle class whose `_new` declares nothing
    /// keeps its allocating caller out of the set, so the fix above cannot
    /// be "taint every handle allocation" — that would put a dead poll on
    /// every `new HashMap()`.
    #[test]
    fn test_may_throw_handle_class_with_nonthrowing_new_leaves_the_allocator_out() {
        let mut p = HirProgram::new();
        let map = push_handle_class(&mut p, "HashMap", vec![]);
        let make_id = p.push_function(alloc_fn("make", map));
        compute(&mut p);
        assert!(
            !p.may_throw.contains(&make_id),
            "a throws-free handle `_new` must not taint the caller"
        );
    }

    /// Build a derived-class constructor whose body is a single
    /// `super(...)` statement resolved to `base_ctor` — the surface form
    /// of a base constructor call, which is a statement rather than a
    /// `Call` expression or an allocation.
    fn super_call_fn(name: &str, base_ctor: FunctionId) -> HirFunction {
        let body = HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::SuperCall(axle_hir::HirSuperCall {
                    args: vec![],
                    base_ctor: Some(base_ctor),
                }),
                Span::dummy(),
            )],
            Span::dummy(),
        );
        dummy_fn(name, body, vec![])
    }

    /// A derived constructor whose only throwing site is `super(...)` into a
    /// throwing base constructor must be tainted `may_throw`: it declares
    /// nothing, throws nothing directly and allocates nothing, so the super
    /// statement is the only edge that can carry the taint.
    #[test]
    fn test_may_throw_super_into_throwing_ctor_taints_the_derived_ctor() {
        let mut p = HirProgram::new();
        let (_, base_ctor) = push_class_with_ctor(
            &mut p,
            "Base",
            vec![HirType::User(axle_hir::TypeId::new(99))],
        );
        let derived_id = p.push_function(super_call_fn(&ctor_of("Derived"), base_ctor));
        compute(&mut p);
        assert!(
            p.may_throw.contains(&derived_id),
            "super-calling a throwing base ctor must taint the derived ctor"
        );
    }

    /// The same edge, through the real front-end. A base constructor whose
    /// only call is to a lambda is tainted by that opaque callee, not by a
    /// declaration — so non-silence forces no `!` on the derived
    /// constructor, and the super statement is the only thing that can carry
    /// the taint to it. A hand-built HIR proves the walk reads `base_ctor`;
    /// this proves sema lowers `super(x)` to a node that carries one.
    #[test]
    fn test_may_throw_super_into_opaquely_tainted_base_taints_the_derived_ctor() {
        let src = "class Base {
    n : i32;
    constructor(x : i32) {
        let f = () => { };
        f();
        self.n = x;
    }
}
class Derived : Base {
    m : i32;
    constructor(x : i32) {
        super(x);
        self.m = x;
    }
}
";
        let program = crate::tests::analyze_code(src).expect("the fixture compiles");
        let fid_of = |name: &str| {
            program
                .functions
                .iter()
                .find(|f| f.name == name)
                .map(|f| f.id)
                .unwrap_or_else(|| panic!("the fixture declares `{name}`"))
        };
        assert!(
            program.may_throw.contains(&fid_of("Base::__ctor")),
            "a lambda call is an opaque callee and taints the base ctor"
        );
        assert!(
            program.may_throw.contains(&fid_of("Derived::__ctor")),
            "the super edge is the only path that carries the taint to the derived ctor"
        );
    }

    /// The super edge propagates the base ctor's verdict, not a blanket
    /// taint: a derived constructor relaying to a non-throwing base stays
    /// out of the set, so no dead poll is forced on its allocation sites.
    #[test]
    fn test_may_throw_super_into_nonthrowing_ctor_leaves_the_derived_ctor_out() {
        let mut p = HirProgram::new();
        let (_, base_ctor) = push_class_with_ctor(&mut p, "Base", vec![]);
        let derived_id = p.push_function(super_call_fn(&ctor_of("Derived"), base_ctor));
        compute(&mut p);
        assert!(
            !p.may_throw.contains(&derived_id),
            "a non-throwing base ctor must not taint the derived ctor"
        );
    }

    /// `compute` is a recompute, not an accumulation — and something already
    /// depends on that: `hir_passes::licm` calls it mid-pipeline, on top of the
    /// scheduled run.
    ///
    /// The property is that both outputs are reassigned wholesale, so a taint
    /// cannot survive the disappearance of what seeded it. Verified by removing
    /// the edge and re-running: the caller's taint goes with the callee's.
    #[test]
    fn test_compute_is_a_recompute_not_an_accumulation() {
        let mut p = HirProgram::new();
        // `caller` is tainted only through its edge to `throwy`.
        p.push_function(dummy_fn(
            "throwy",
            empty_block(),
            vec![HirType::User(axle_hir::TypeId::new(1))],
        ));
        let callee = p.functions[0].id;
        let call = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Unit,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(callee),
                args: vec![],
                callee_span: Span::dummy(),
                effect: Default::default(),
            }),
        );
        let body = HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(call), Span::dummy())],
            Span::dummy(),
        );
        p.push_function(dummy_fn("caller", body, vec![]));
        let caller = p.functions[1].id;

        compute(&mut p);
        assert!(p.may_throw.contains(&caller), "the edge taints the caller");
        let once = p.may_throw.clone();
        compute(&mut p);
        assert_eq!(p.may_throw, once, "a second run must change nothing");
        assert!(
            p.functions
                .iter()
                .all(|f| f.may_throw == p.may_throw.contains(&f.id)),
            "the per-function mirror stays in lockstep with the table"
        );

        // Drop the edge, as `fault_lower` does when it retargets a bounded
        // accessor to a raw access, and the caller's taint must drop with it.
        p.functions[1].body = empty_block();
        compute(&mut p);
        assert!(
            !p.may_throw.contains(&caller),
            "a taint whose only source is gone does not survive a recompute"
        );
        assert!(
            p.may_throw.contains(&callee),
            "the callee still declares it throws"
        );
    }
}
