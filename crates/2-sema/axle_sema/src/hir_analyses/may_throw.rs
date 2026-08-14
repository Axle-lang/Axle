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
//! `native` functions are classified by their **declared `throws`
//! clause**, not assumed-worst. A native fn's body is opaque Rust,
//! but the `.axle` `native fn` declaration's `throws` list is the
//! FFI contract: the `#[axle_native]` impl is written against it and
//! `axle_stdlib/build.rs` enforces the `.axle` ↔ native pairing. So
//! a native fn with an empty `throws` is trusted exactly like an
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

use crate::hir_analyses::trait_dispatch_rows::build_table;
use axle_hir::naming::ctor_of;
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{
    FunctionId, HirCallTarget, HirExpr, HirExprKind, HirProgram, HirStmt, HirStmtKind, HirTypeDef,
    TypeId,
};
use std::collections::{HashMap, HashSet};

/// Populate `program.may_throw` with every function id whose body
/// can possibly propagate an exception. Idempotent — call once
/// after `slot_class::run`.
pub(crate) fn compute(program: &mut HirProgram) {
    // Resolve each class' ctor `FunctionId` so the call-graph scan
    // can treat `new Foo(args)` precisely. Only the ctor map is
    // needed here — avoid the full `TypeIndices::compute` (codegen
    // recomputes it later anyway and we don't need `class_defs` /
    // `class_bases` / `class_by_name`).
    // Index `name → FunctionId` in one pass over `functions` so the
    // ctor resolution below is O(1) per class instead of re-scanning
    // every function for each class — keeping the whole build at
    // O(F + T) as the module docstring claims.
    let fn_by_name: HashMap<&str, FunctionId> = program
        .functions
        .iter()
        .map(|f| (f.name.as_str(), f.id))
        .collect();
    let ctor_lookup: HashMap<axle_hir::TypeId, FunctionId> = program
        .types
        .iter()
        .filter_map(|(class_id, def)| match def {
            HirTypeDef::Class { name, .. } | HirTypeDef::Exception { name, .. } => fn_by_name
                .get(ctor_of(name).as_str())
                .map(|ctor_fid| (*class_id, *ctor_fid)),
            HirTypeDef::Struct { .. }
            | HirTypeDef::Trait { .. }
            | HirTypeDef::Enum { .. }
            | HirTypeDef::Alias { .. } => None,
        })
        .collect();

    // Resolve every `(class, method)` pair to its `FunctionId`,
    // mirroring codegen's `resolve_method_with_id`: a class' method
    // bodies live as top-level `HirFunction` entries, indexed by
    // `MethodId` into `HirTypeDef::Class::methods`. With this,
    // `HirCallTarget::Method` is treated as a precise call edge
    // instead of an unconditional `unresolvable` taint — otherwise
    // *every* function calling *any* method (e.g. `m.put(...)`)
    // would be marked `may_throw`.
    // Seed functions (an unconditional taint) and `callers[g]` = the
    // functions that statically call `g` — the inverse edges the taint
    // flows along. Both keyed by `FunctionId.0` so the kernel's
    // `dataflow::propagate` (bare-`u32` worklist) drives the fixpoint.
    // Built in one body walk per function, then propagated.
    let mut seeds: Vec<u32> = Vec::new();
    let mut callers: HashMap<u32, Vec<u32>> = HashMap::new();

    // Single body walk per function: collect seed predicate and the
    // set of statically-known callees in one pass.
    let stdlib_handle_classes = &program.stdlib_handle_classes;
    // The dispatch rows, as a value. `program.trait_dispatch_rows` is not
    // filled until its own pass, far later in the schedule, so the table is
    // derived here from the same pure builder rather than read — see
    // `trait_dispatch_rows::build_table` for why it must be that builder and
    // not a second copy of the resolution.
    //
    // Re-keyed by trait: the table is keyed `(trait, class)`, so answering
    // "every body this trait's slot `i` can reach" from it means a full scan,
    // once per trait call site in the program. The scan is done once here.
    let mut rows_by_trait: HashMap<TypeId, Vec<&Vec<FunctionId>>> = HashMap::new();
    let table = build_table(program);
    for ((trait_id, _class), row) in &table {
        rows_by_trait.entry(*trait_id).or_default().push(row);
    }
    for f in &program.functions {
        let mut scanner = BodyScanner {
            ctor_lookup: &ctor_lookup,
            program: &*program,
            rows_by_trait: &rows_by_trait,
            stdlib_handle_classes,
            direct_throw: false,
            unresolvable: false,
            callees: HashSet::new(),
        };
        walk_hir_block(&mut scanner, &f.body);

        // Seed the set if any unconditional taint applies. `native`
        // fns are NOT auto-seeded: their declared `throws` clause is
        // the FFI contract (see module docs), so `!f.throws.is_empty()`
        // classifies them just like Axle fns.
        let seeded = !f.throws.is_empty() || scanner.direct_throw || scanner.unresolvable;
        if seeded {
            seeds.push(f.id.0);
        }

        // Wire the inverse edges (caller `f` → callee `g`).
        for callee in scanner.callees {
            callers.entry(callee.0).or_default().push(f.id.0);
        }
    }

    // Worklist propagation along the inverse (caller) edges: a taint at
    // `g` flows to everything that reaches `g`. The kernel owns the
    // worklist; the seeds + edge relation are the policy.
    let tainted = axle_sema_kernel::dataflow::propagate(seeds, |g| {
        callers.get(&g).cloned().unwrap_or_default()
    });
    let set: HashSet<FunctionId> = tainted.into_iter().map(FunctionId::new).collect();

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

/// Single-pass body scanner — collects the may_throw seed predicate
/// (`direct_throw`, `unresolvable`) and the set of statically-known
/// callees in one walk per function. The seed sets are immutable
/// after this scan, so the fixpoint only re-evaluates predicate
/// implications, never the bodies.
struct BodyScanner<'a> {
    ctor_lookup: &'a HashMap<axle_hir::TypeId, FunctionId>,
    /// The program, so a `HirCallTarget::Method` resolves through
    /// `resolve_call_fid` to a precise call edge instead of an
    /// `unresolvable` taint.
    program: &'a HirProgram,
    /// Every implementing class' dispatch row, grouped by trait, so a
    /// `TraitMethod` target resolves to the closed set of bodies codegen's
    /// `switch` can reach in one lookup rather than a scan of the whole table.
    rows_by_trait: &'a HashMap<TypeId, Vec<&'a Vec<FunctionId>>>,
    /// Stdlib handle classes (`HashMap`, `File`, …). Their ctor is the
    /// synthesised FFI `_new()` — registered in `program.functions`
    /// under the mangled symbol, NOT `ctor_of(name)`, so it never
    /// lands in `ctor_lookup`. That miss must not taint the caller:
    /// the synthesised `_new` ctor is `throws`-free by construction.
    stdlib_handle_classes: &'a HashSet<axle_hir::TypeId>,
    /// `true` once a `HirStmtKind::Throw` is seen anywhere in the body.
    direct_throw: bool,
    /// `true` once a call target cannot be resolved to a `FunctionId`
    /// — a method or constructor missing from its lookup table. Post
    /// sema this should be rare; it stays a conservative taint.
    unresolvable: bool,
    /// FunctionIds called statically (via `Function(id)` or
    /// `Constructor(class with ctor)`). Used to wire inverse edges.
    callees: HashSet<FunctionId>,
}

impl<'a> BodyScanner<'a> {
    /// Record the call edge from a `new Foo(args)` allocation site to
    /// `Foo`'s constructor — the surface lowers `new` to an allocation
    /// expression (`HeapAlloc` / `StackAlloc` / `SharedAlloc` /
    /// `ArenaAlloc`), never to a `HirCallTarget::Constructor`, so the
    /// `Call` arm below never sees it. Without this edge the fixpoint
    /// never taints the allocating function, the caller skips its
    /// post-call poll, and a throwing constructor's exception is
    /// swallowed. The resolution mirrors the `Constructor` arm exactly:
    /// a found ctor is a precise edge; a stdlib handle class' missing
    /// `ctor_of` is the synthesised `throws`-free `_new` (no taint); a
    /// genuine miss stays conservative.
    fn record_ctor_edge(&mut self, ty: axle_hir::TypeId) {
        match self.ctor_lookup.get(&ty) {
            Some(ctor_id) => {
                self.callees.insert(*ctor_id);
            }
            None if self.stdlib_handle_classes.contains(&ty) => {}
            None => {
                self.unresolvable = true;
            }
        }
    }
}

impl<'a> HirVisit for BodyScanner<'a> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if matches!(stmt.kind, HirStmtKind::Throw(_)) {
            self.direct_throw = true;
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        // `await` / `.join()` can raise `IllegalStateException` at
        // runtime (consumed / wrong-verb handle), an awaited coroutine
        // re-raises its body's pending exception on the awaiting thread,
        // and `.timeout(ms)` raises `TimeoutException` on expiry. A
        // conservative taint so the caller emits its post-call poll; the
        // taint is independent of whether the awaited fn itself throws.
        if matches!(
            expr.kind,
            HirExprKind::Await(_) | HirExprKind::AwaitTimeout(_)
        ) {
            self.direct_throw = true;
        }
        // `new Foo(args)` is lowered to an allocation expression, not a
        // `HirCallTarget::Constructor`. Treat the allocation as a call
        // edge to `Foo`'s ctor so a throwing constructor taints the
        // allocating function (then the caller's post-call poll fires).
        // The alloc-variant set lives once in `HirExpr::allocation_ctor_type`
        // (lock-step with `alloc_tier`), so a new allocation kind can't
        // silently drop the ctor edge here.
        if let Some(ty) = expr.allocation_ctor_type() {
            self.record_ctor_edge(ty);
        }
        if let HirExprKind::Call(call) = &expr.kind {
            match &call.target {
                HirCallTarget::Function(id) => {
                    self.callees.insert(*id);
                }
                HirCallTarget::Method { .. } => {
                    // Resolve the method to its `FunctionId` (shared
                    // positional resolver) and treat it as a normal call
                    // edge — the worklist then propagates `may_throw`
                    // precisely. A genuine miss (should not happen
                    // post-sema) stays conservative.
                    match self.program.resolve_call_fid(&call.target) {
                        Some(fid) => {
                            self.callees.insert(fid);
                        }
                        None => {
                            self.unresolvable = true;
                        }
                    }
                }
                HirCallTarget::Constructor(type_id) => match self.ctor_lookup.get(type_id) {
                    Some(ctor_id) => {
                        self.callees.insert(*ctor_id);
                    }
                    None if self.stdlib_handle_classes.contains(type_id) => {
                        // Stdlib handle class: its ctor is the
                        // synthesised FFI `_new()`, registered under
                        // the mangled symbol (not `ctor_of`) so it
                        // misses `ctor_lookup`. `_new` is synthesised
                        // `throws`-free, so the miss is not a taint —
                        // otherwise every `new HashMap()` would taint
                        // its caller into emitting a dead exception poll.
                    }
                    None => {
                        // A genuine unresolved ctor (user class with
                        // no registered ctor) — stay conservative.
                        self.unresolvable = true;
                    }
                },
                HirCallTarget::TraitMethod {
                    trait_id,
                    method_index,
                } => {
                    // A trait call dispatches to a CLOSED set of bodies:
                    // codegen emits a `switch` over exactly these rows, keyed
                    // on the receiver's `__type_id`, whose default arm calls
                    // `axle_panic_msg` and aborts (`expr::trait_dispatch`). A
                    // receiver outside the set therefore never runs any body
                    // at all, so the join over the set bounds what can throw
                    // — and if the set were wrong, the dispatch would be
                    // wrong first. Taking every edge instead of a taint is
                    // what stops a single trait call from marking its whole
                    // caller chain as throwing.
                    let idx = *method_index as usize;
                    let mut resolved = false;
                    for row in self.rows_by_trait.get(trait_id).into_iter().flatten() {
                        if let Some(fid) = row.get(idx) {
                            self.callees.insert(*fid);
                            resolved = true;
                        }
                    }
                    // No row for the trait at all: the table and the type
                    // checker disagree, which is the drift `trait_dispatch`
                    // refuses to emit for. Stay conservative rather than
                    // claim an empty join proves nothing throws.
                    if !resolved {
                        self.unresolvable = true;
                    }
                }
                HirCallTarget::Indirect(_) | HirCallTarget::Import(_) => {
                    // An indirect call through a function value has no
                    // resolvable callee here and an import is an unresolved
                    // cross-module callee — the concrete throws-behaviour is
                    // unknown, so stay conservative (mirrors `TraitMethod`).
                    // Assuming non-throwing could drop the caller's
                    // post-call unwind poll and let an exception silently
                    // skip its handler; the taint only ever adds a poll.
                    self.unresolvable = true;
                }
                HirCallTarget::Builtin(_) | HirCallTarget::VectorBuiltin { .. } => {
                    // Builtins are pure printf wrappers etc. — never
                    // throw. VectorBuiltin lowers to LLVM vector
                    // intrinsics that cannot throw either.
                }
            }
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{
        HirBlock, HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirFunction, HirNodeId,
        HirProgram, HirStmt, HirStmtKind, HirType,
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
        // A native fn's declared `throws` clause is its FFI contract.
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
    /// `throws` iff `ctor_throws` is non-empty. Returns the class
    /// `TypeId`, so a fixture can build a `new <name>()` alloc against
    /// it.
    fn push_class_with_ctor(
        p: &mut HirProgram,
        name: &str,
        ctor_throws: Vec<HirType>,
    ) -> axle_hir::TypeId {
        let class_id = p.push_type(HirTypeDef::Class {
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
        });
        p.push_function(dummy_fn(&ctor_of(name), empty_block(), ctor_throws));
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
        let foo = push_class_with_ctor(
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
        let foo = push_class_with_ctor(&mut p, "Foo", vec![]);
        let make_id = p.push_function(alloc_fn("make", foo));
        compute(&mut p);
        assert!(
            !p.may_throw.contains(&make_id),
            "a non-throwing ctor must not taint the caller"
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
