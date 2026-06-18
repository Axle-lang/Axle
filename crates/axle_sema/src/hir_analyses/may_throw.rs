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
//!   call paths that don't pass via `lower_llvm_call` today, so they
//!   aren't relevant for the polling skip.
//!
//! Algorithmic shape: `O(N + E)` where `N` is the function count and
//! `E` the call-graph edge count. A single body walk per function
//! collects (a) the seed predicate (`throws T` / direct throw /
//! unresolved method or ctor) and (b) the set of statically
//! known callees. The fixpoint is then propagated via a worklist on
//! the *inverse* call graph (callers of a freshly-tainted function
//! become candidates) — each function id enters the worklist at most
//! once. The earlier implementation re-walked every body on every
//! fixpoint pass, which was `O(N · D)` (D = call-graph depth) and
//! quadratic on the stdlib once depth started biting.

use axle_hir::naming::ctor_of;
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{
    FunctionId, HirCallTarget, HirExpr, HirExprKind, HirProgram, HirStmt, HirStmtKind, HirTypeDef,
};
use std::collections::{HashMap, HashSet, VecDeque};

/// Populate `program.may_throw` with every function id whose body
/// can possibly propagate an exception. Idempotent — call once
/// after `slot_class::run`.
pub(crate) fn compute(program: &mut HirProgram) {
    // Resolve each class' ctor `FunctionId` so the call-graph scan
    // can treat `new Foo(args)` precisely. Only the ctor map is
    // needed here — avoid the full `TypeIndices::compute` (codegen
    // recomputes it later anyway and we don't need `class_defs` /
    // `class_bases` / `class_by_name`).
    let ctor_lookup: HashMap<axle_hir::TypeId, FunctionId> = program
        .types
        .iter()
        .filter_map(|(class_id, def)| match def {
            HirTypeDef::Class { name, .. } => {
                let qualified = ctor_of(name);
                program
                    .functions
                    .iter()
                    .find(|f| f.name == qualified)
                    .map(|ctor_fn| (*class_id, ctor_fn.id))
            }
            HirTypeDef::Struct { .. }
            | HirTypeDef::Interface { .. }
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
    let method_lookup: HashMap<(axle_hir::TypeId, axle_hir::MethodId), FunctionId> = program
        .types
        .iter()
        .filter_map(|(class_id, def)| match def {
            HirTypeDef::Class { methods, .. } => Some((*class_id, methods)),
            _ => None,
        })
        .flat_map(|(class_id, methods)| {
            methods
                .iter()
                .enumerate()
                .map(move |(midx, fid)| ((class_id, axle_hir::MethodId::new(midx as u32)), *fid))
        })
        .collect();

    let mut set: HashSet<FunctionId> = HashSet::new();
    let mut worklist: VecDeque<FunctionId> = VecDeque::new();
    // `callers[g]` = functions that statically call `g`. Built in the
    // same single body walk that produces the seed predicate, then
    // consumed by the propagation loop. A `FunctionId` whose callers
    // we never need (no path tainted) costs O(1) to leave behind.
    let mut callers: HashMap<FunctionId, Vec<FunctionId>> = HashMap::new();

    // Single body walk per function: collect seed predicate and the
    // set of statically-known callees in one pass.
    let stdlib_handle_classes = &program.stdlib_handle_classes;
    for f in &program.functions {
        let mut scanner = BodyScanner {
            ctor_lookup: &ctor_lookup,
            method_lookup: &method_lookup,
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
            set.insert(f.id);
            worklist.push_back(f.id);
        }

        // Wire the inverse edges (caller `f` → callee `g`).
        for callee in scanner.callees {
            callers.entry(callee).or_default().push(f.id);
        }
    }

    // Worklist propagation: each FunctionId is enqueued at most
    // once (guarded by `set.insert` returning `true`). Total work is
    // bounded by the inverse-edge count.
    while let Some(g) = worklist.pop_front() {
        if let Some(cs) = callers.get(&g) {
            for &c in cs {
                if set.insert(c) {
                    worklist.push_back(c);
                }
            }
        }
    }

    // Mirror the result onto each `HirFunction.may_throw` flag so
    // downstream HIR-mut passes / future readers can ask the
    // function directly without round-tripping through the
    // program-wide `HashSet`. The two representations are kept
    // strictly in lockstep here — flipping a reader off the
    // HashSet onto the per-function flag is then a one-line
    // change with no analysis re-run needed. The HashSet stays
    // the canonical lookup-table for callers that scan many
    // function ids in a tight loop (codegen's
    // `emit_post_call_unwind_check`).
    for f in program.functions.iter_mut() {
        f.may_throw = set.contains(&f.id);
    }
    program.may_throw = set;
}

/// Single-pass body scanner — collects the may_throw seed predicate
/// (`direct_throw`, `unresolvable`) and the set of statically-known
/// callees in one walk per function. One walk replaces an earlier
/// re-walk-per-fixpoint-iteration shape; the seed sets are immutable
/// after the initial scan so the fixpoint only re-evaluates predicate
/// implications, not the bodies.
struct BodyScanner<'a> {
    ctor_lookup: &'a HashMap<axle_hir::TypeId, FunctionId>,
    /// `(class, method)` → `FunctionId`, so a `HirCallTarget::Method`
    /// becomes a precise call edge instead of an `unresolvable` taint.
    method_lookup: &'a HashMap<(axle_hir::TypeId, axle_hir::MethodId), FunctionId>,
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
        if let HirExprKind::Call(call) = &expr.kind {
            match &call.target {
                HirCallTarget::Function(id) => {
                    self.callees.insert(*id);
                }
                HirCallTarget::Method { class, method } => {
                    // Resolve the method to its `FunctionId` and treat
                    // it as a normal call edge — the worklist then
                    // propagates `may_throw` precisely. A genuine miss
                    // (should not happen post-sema) stays conservative.
                    match self.method_lookup.get(&(*class, *method)) {
                        Some(fid) => {
                            self.callees.insert(*fid);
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
                        // `throws`-free — not a taint. Without this,
                        // every function that does `new HashMap()`
                        // was wrongly tainted `may_throw`, forcing
                        // its callers to emit a dead exception poll.
                    }
                    None => {
                        // A genuine unresolved ctor (user class with
                        // no registered ctor) — stay conservative.
                        self.unresolvable = true;
                    }
                },
                HirCallTarget::InterfaceMethod { .. } => {
                    // An interface call can dispatch to any implementing
                    // class body — without resolving the concrete target
                    // the precise edge is unknown, so stay conservative
                    // (the caller emits its post-call poll).
                    self.unresolvable = true;
                }
                HirCallTarget::Builtin(_)
                | HirCallTarget::VectorBuiltin { .. }
                | HirCallTarget::Lambda(_)
                | HirCallTarget::Import(_) => {
                    // Builtins are pure printf wrappers etc. — never
                    // throw. VectorBuiltin lowers to LLVM vector
                    // intrinsics that cannot throw either. Lambdas /
                    // imports go through paths that aren't
                    // polling-instrumented today; treat them as
                    // not-throwing for the may_throw analysis.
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
}
