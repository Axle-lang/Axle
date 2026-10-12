//! HIR-based exception-coverage analysis (E0005).
//!
//! For each function, verifies that every thrown — or propagated, via a
//! call to a callee whose `!` error set lists `X` — exception `X` is
//! either:
//!
//! 1. Wrapped in a `try-catch` whose catch clause covers `X`, or
//! 2. Declared in the enclosing function's own `!` error set.
//!
//! Reports [`ErrorCode::E0005`] otherwise.
//!
//! This holds for *every* throwable — `RuntimeException` and `Error`
//! families included — and on both sides of the standard-library seam. A
//! function's `!` set is therefore its complete contract, whoever wrote it.
//!
//! Covers `HirCallTarget::Function`, `Method`, and `Constructor`
//! (a throwing constructor declares its set with `constructor(...) ! X`),
//! the constructor an allocation runs, and the base constructor a
//! `super(args)` statement runs. `Builtin`, `Lambda`, and `Import` targets
//! carry no static error set.
//!
//! A `spawn f()` or a call to an `async fn` charges nothing at the launch: the
//! callee's set travels with the `Future` handle (`handle_origins`).
//!
//! ## Coverage is decided by `TypeId`, aligned with codegen's catch
//!
//! Catch / `throws` coverage is decided here by **`TypeId`** membership
//! (`is_covered_chain` over the thrown class's `base` id-chain), the same
//! identity model codegen uses for its `catch` dispatch
//! (`HirProgram::catch_closure`, seeded by `hir_analyses::subclass_closure`).
//! Keying on the id rather than the simple class name closes the
//! cross-module aliasing hole: two distinct exception classes that share a
//! simple name in two crates no longer cover one another, so sema's verdict
//! cannot diverge from codegen's id-based dispatch. A user
//! exception subtyping a stdlib exception and caught by a parent exercises
//! the id alignment — see
//! `tests/samples/compile_pass/exceptions/user_subtype_stdlib_caught_by_parent.axle`.
//!
//! Implemented as a `HirVisit`: recursion into sub-expressions /
//! sub-blocks is delegated to `walk_hir_*`; only the arms that need
//! custom logic (`HirStmtKind::TryCatch` for stack push/pop,
//! `HirStmtKind::SuperCall`, `HirExprKind::Call` and the allocation
//! variants for coverage checking) are overridden.

use std::collections::HashSet;

use axle_diagnostics::Span;
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{
    FunctionId, HirCallTarget, HirExpr, HirExprKind, HirProgram, HirStmt, HirStmtKind, HirType,
    HirTypeDef, SpawnRuntime, TypeId, TypeIndices,
};

use super::handle_origins::{self, carries_handle, HandleOrigins};
use crate::error::SemanticError;
use crate::hir_checks::harness;

// The identity questions this walk asks live in `axle_hir`, where the
// call-fact builder asks the same two about a call site; re-exported so a
// consumer names one module rather than two halves of one subject.
pub(in crate::hir_checks) use axle_hir::query::exception_coverage::{
    is_covered_chain, thrown_chains, thrown_name_chain, type_name, user_facing_callee,
};

/// Entry point — called by `build_with_ctx` after the HIR is built.
pub(crate) fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    let indices = TypeIndices::compute(program);
    harness::for_each_user_function(program, errors, |f, errors| {
        // The function's own `!` set, as the `TypeId` of each declared
        // exception class — coverage is decided by id, not simple name,
        // so a same-named class from another crate cannot alias it.
        let own: HashSet<TypeId> = f.throws.iter().filter_map(|t| t.peel_class_id()).collect();
        let origins = HandleOrigins::of(program, &indices, f);

        let mut visitor = ExceptionVisitor {
            program,
            indices: &indices,
            own: &own,
            origins: &origins,
            enclosing_class: f.kind.class(),
            catch_stack: Vec::new(),
            errors,
        };
        visitor.visit_block(&f.body);
        // A body's trailing expression is the function's value when the
        // result type is a handle's, so it leaves the frame like a `return`.
        if carries_handle(&f.return_type) {
            if let Some(tail) = &f.body.result {
                visitor.charge_leaving(tail);
            }
        }
    });
}

/// Where a callee's `!` set is charged: what covers it, and how the
/// diagnostic names the site.
#[derive(Debug, Clone, Copy)]
enum ChargeSite {
    /// A call, an allocation, a `super(...)` — the callee runs here.
    Call,
    /// A launched callee's handle is consumed here.
    Consumed,
    /// A launched callee's handle leaves the function: no `catch` of it covers.
    Leaving,
}

struct ExceptionVisitor<'a> {
    program: &'a HirProgram,
    indices: &'a TypeIndices<'a>,
    own: &'a HashSet<TypeId>,
    /// The launches each local's handles were minted by.
    origins: &'a HandleOrigins<FunctionId>,
    /// The class the walked function belongs to, when it has one — what a
    /// `super(...)` with no pre-resolved callee needs to reach its base.
    enclosing_class: Option<TypeId>,
    catch_stack: Vec<HashSet<TypeId>>,
    errors: &'a mut Vec<SemanticError>,
}

impl<'a> HirVisit for ExceptionVisitor<'a> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match &stmt.kind {
            HirStmtKind::TryCatch(tc) => self.visit_try_catch(tc),
            HirStmtKind::Throw(t) => {
                self.check_throw(&t.value);
                walk_hir_stmt(self, stmt);
            }
            // `super(args)` runs the base constructor from a statement, so neither
            // the `Call` arm nor the allocation arms see it; its `!` set needs the
            // same coverage, or a derived constructor relays a checked exception
            // unattested.
            //
            // The callee is the one codegen will call, not always the one lowering
            // named: `resolve_super_target` climbs `method_tables` while
            // `hir_codegen::expr::super_call` falls back to the constructor index.
            // Two tables, so a `None` here is not "no body runs" — reading it that
            // way leaves exactly the call sema could not name unattested.
            HirStmtKind::SuperCall(sc) => {
                if let Some(fid) = sc.base_ctor.or_else(|| self.enclosing_base_ctor()) {
                    self.check_callee_throws(fid, stmt.span, ChargeSite::Call);
                }
                walk_hir_stmt(self, stmt);
            }
            HirStmtKind::Return(Some(value)) => {
                self.charge_leaving(value);
                walk_hir_stmt(self, stmt);
            }
            _ => walk_hir_stmt(self, stmt),
        }
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            // A task raises where its handle is consumed, so the launch charges
            // nothing; its operands are still calls this frame makes.
            HirExprKind::Spawn(s) if matches!(s.runtime, SpawnRuntime::Task) => {
                walk_hir_expr(self, &s.call);
                return;
            }
            HirExprKind::Call(c) => {
                if let Some(fid) = self.callee_fid(&c.target) {
                    // An `async fn` body runs when its handle is driven: its
                    // `!` set is charged at the consuming verb instead.
                    if !self.is_async_fn(fid) {
                        self.check_callee_throws(fid, expr.span, ChargeSite::Call);
                    }
                } else if let HirCallTarget::TraitMethod {
                    trait_id,
                    method_index,
                } = c.target
                {
                    self.check_trait_method_throws(trait_id, method_index, expr.span);
                }
                self.charge_each_leaving(&c.args);
            }
            // `new Foo(args)` lowers to an allocation, not a
            // `HirCallTarget::Constructor`, so the `Call` arm never sees it.
            // Resolve the ctor and run the same coverage check, or a
            // constructor's checked `!` set is bypassed at every `new` site.
            HirExprKind::HeapAlloc(_)
            | HirExprKind::StackAlloc(_)
            | HirExprKind::SharedAlloc(_)
            | HirExprKind::ArenaAlloc(_) => {
                // The constructor this site runs, when the lowering resolved
                // one. The class-level edge reaches the class's *first*
                // constructor, so a throwing overload behind it would go
                // unattested and its checked exception would cross a caller
                // that never declared it. A class with no constructor of its
                // own carries no stamp, and only then is the ancestor's read.
                if let Some(fid) = expr.allocation_ctor_fid() {
                    self.check_callee_throws(fid, expr.span, ChargeSite::Call);
                } else if let Some(class) = expr.allocation_ctor_type() {
                    self.check_ctor_throws(class, expr.span);
                }
                self.charge_each_leaving(expr.allocation_args().unwrap_or(&[]));
            }
            HirExprKind::Await(a) => self.charge_consumed(&a.future, expr.span),
            HirExprKind::AwaitTimeout(t) => self.charge_consumed(&t.future, expr.span),
            HirExprKind::Assign(a) => {
                if a.target.local_root().is_none() {
                    self.charge_leaving(&a.value);
                }
            }
            // A struct's fields are read back through field reads, which no
            // origin follows: the handle leaves the frame's tracking here.
            HirExprKind::StructInit(s) => {
                for field in &s.fields {
                    self.charge_leaving(&field.value);
                }
            }
            _ => {}
        }
        walk_hir_expr(self, expr);
    }
}

impl<'a> ExceptionVisitor<'a> {
    /// Verify a `try`/`catch`, then walk the protected and unprotected
    /// regions with the right catch frame active.
    ///
    /// The try body is walked with the catch set pushed so a throw / call
    /// inside it sees the handler; the catch bodies and the finally block
    /// are walked **after** popping that frame, because they are NOT
    /// protected by their own try's clauses — a re-throw inside
    /// `catch e : IOException` propagates to an outer catch or the
    /// enclosing function's `!` set, not back into the same handler.
    fn visit_try_catch(&mut self, tc: &axle_hir::HirTryCatchStmt) {
        self.check_catch_targets(tc);

        let caught: HashSet<TypeId> = tc
            .catches
            .iter()
            .flat_map(|c| &c.exception_types)
            .filter_map(|ty| ty.peel_class_id())
            .collect();
        self.catch_stack.push(caught);
        walk_hir_block(self, &tc.try_block);
        self.catch_stack.pop();

        for c in &tc.catches {
            walk_hir_block(self, &c.body);
        }
        if let Some(finally_block) = &tc.finally_block {
            walk_hir_block(self, finally_block);
        }
    }

    /// Resolve `fid`'s declared `!` set and run the coverage check. The set
    /// and name are cloned so the loop can borrow `self` mutably without
    /// holding the `self.program` borrow `callee` carries (the sets are tiny).
    fn check_callee_throws(&mut self, fid: FunctionId, span: Span, site: ChargeSite) {
        let Some(callee) = self.program.try_function(fid) else {
            return;
        };
        let throws = callee.throws.clone();
        let callee_name = callee.name.clone();
        self.check_throws_set(&throws, &callee_name, span, site);
    }

    fn is_async_fn(&self, fid: FunctionId) -> bool {
        self.program.try_function(fid).is_some_and(|f| f.is_async)
    }

    /// Charge, at the verb consuming `handle`, the `!` sets of the launches
    /// it was minted by. A plain call consumed on the spot was charged at the
    /// call already, under the same catch frames.
    fn charge_consumed(&mut self, handle: &HirExpr, span: Span) {
        if let HirExprKind::Call(c) = &handle.kind {
            if self
                .callee_fid(&c.target)
                .is_some_and(|fid| !self.is_async_fn(fid))
            {
                return;
            }
        }
        for fid in self.origins.minters(self.program, self.indices, handle) {
            self.check_callee_throws(fid, span, ChargeSite::Consumed);
        }
    }

    /// Charge, against the function's own `!` set, the launches a handle
    /// held in `value` was minted by, when `value` leaves the frame.
    fn charge_leaving(&mut self, value: &HirExpr) {
        if !carries_handle(&value.ty) {
            return;
        }
        for fid in self.origins.minters(self.program, self.indices, value) {
            self.check_callee_throws(fid, value.span, ChargeSite::Leaving);
        }
    }

    fn charge_each_leaving(&mut self, values: &[HirExpr]) {
        for value in values {
            self.charge_leaving(value);
        }
    }

    /// A call through a trait-typed receiver has no single static callee, but
    /// the trait *contract* declares the method's `!` set — the union every
    /// implementer must honour. Checking it keeps a checked exception from
    /// crossing a trait-typed call unhandled (total non-silence), though the
    /// concrete body is selected only at runtime by `__type_id`.
    fn check_trait_method_throws(&mut self, trait_id: TypeId, method_index: u32, span: Span) {
        let (throws, callee_name) = {
            let HirTypeDef::Trait { methods, name, .. } = self.program.type_def(trait_id) else {
                return;
            };
            let Some(contract) = methods.get(method_index as usize) else {
                return;
            };
            (
                contract.throws.clone(),
                format!("{}.{}", name, contract.name),
            )
        };
        self.check_throws_set(&throws, &callee_name, span, ChargeSite::Call);
    }

    /// Coverage check for every exception in a declared `!` throws set: each
    /// must be caught by an active frame or declared in the enclosing
    /// function's own `!` set — the own set alone where a handle leaves the
    /// function. Shared by the direct-call / `new` paths, the trait-dispatch
    /// path and the handle paths, so one rule governs every callee.
    fn check_throws_set(
        &mut self,
        throws: &[HirType],
        callee_name: &str,
        span: Span,
        site: ChargeSite,
    ) {
        for thrown in throws {
            let Some(name) = type_name(self.program, thrown) else {
                continue;
            };
            // Match the thrown class against the catch / throws set
            // polymorphically: `catch (Exception e)` covers any subclass, so walk
            // `thrown`'s base chain and match at any level. The one id-chain
            // drives both coverage and the checked-family verdict, so the two
            // cannot disagree about which class they mean. The name the
            // diagnostic reports comes from the callee's declared throws.
            let (id_chain, _) = thrown_chains(self.program, thrown);
            let frames: &[HashSet<TypeId>] = match site {
                ChargeSite::Call | ChargeSite::Consumed => &self.catch_stack,
                ChargeSite::Leaving => &[],
            };
            if is_covered_chain(&id_chain, self.own, frames) {
                continue;
            }
            let callee = user_facing_callee(callee_name);
            self.errors.push(match site {
                ChargeSite::Call => {
                    SemanticError::unhandled_exception_from_call(callee, &name, span)
                }
                ChargeSite::Consumed => {
                    SemanticError::unhandled_exception_from_await(callee, &name, span)
                }
                ChargeSite::Leaving => SemanticError::handle_exception_escapes(callee, &name, span),
            });
        }
    }

    /// Resolve the constructor of the class allocated by `new Foo()` and
    /// run the same coverage check as a direct call to it. A stdlib handle
    /// class registers its `_new` under its mangled symbol, never under
    /// `ctor_of`, so the ctor index misses it by construction; the class
    /// nominates that ctor in `ClassFacts::handle_ctor`, and it is read here
    /// for the same reason `may_throw` reads it — its declared `!` set is a
    /// fact, and a consumer that assumed it empty would let the exception
    /// cross `new Foo()` unattested. A class with neither (no throwing
    /// constructor) is a no-op.
    fn check_ctor_throws(&mut self, class: TypeId, span: Span) {
        if let Some(fid) = handle_origins::ctor_fid(self.program, self.indices, class) {
            self.check_callee_throws(fid, span, ChargeSite::Call);
        }
    }

    /// The immediate base's constructor, for a `super(…)` site the lowering
    /// did not resolve. The immediate base and not the base *chain*: a climb
    /// would attest a callee no call site names.
    ///
    /// The lowering resolves the target for every `super(…)` it accepts, so a
    /// node reaching here with none is on a path whose refusal has already
    /// been reported — this read keeps the coverage verdict from depending on
    /// which of the two errors a caller reads first.
    fn enclosing_base_ctor(&self) -> Option<FunctionId> {
        let base = (*self.indices.class_bases.get(&self.enclosing_class?)?)?;
        self.indices.constructor(base)
    }

    /// Reject a catch target that does not derive from `Exception` —
    /// covers bare user classes (`catch e : MyData`) and bare names that
    /// shadow a stdlib exception (`catch e : EOFException` for a user
    /// `class EOFException {}` without `extends`). Codegen's dispatch
    /// table would silently never match such a target otherwise.
    fn check_catch_targets(&mut self, tc: &axle_hir::HirTryCatchStmt) {
        for c in &tc.catches {
            for ty in &c.exception_types {
                if !self.type_is_throwable(ty) {
                    let name = thrown_name_chain(self.program, ty)
                        .first()
                        .cloned()
                        .unwrap_or_default();
                    self.errors
                        .push(SemanticError::catch_non_throwable(&name, c.span));
                }
            }
        }
    }

    /// Coverage check on a `throw expr`. A non-throwable thrown value is
    /// E0014-class (reported here as `throw_non_exception`); a throwable must
    /// be declared in the enclosing `!` set or caught.
    fn check_throw(&mut self, e: &HirExpr) {
        // One walk yields both chains: the name-chain is the diagnostic's
        // display name, the id-chain (codegen-aligned) decides coverage.
        let (id_chain, name_chain) = thrown_chains(self.program, &e.ty);
        // A throw site requires an ACTUAL throwable class: peel to a class id and
        // confirm it derives from a stdlib root. Stricter than the shared
        // `type_is_throwable` (whose `None => true` serves only the catch-target
        // path): a pointer-like non-class value clears the upstream throw gate but
        // peels to `None`, and accepting it would stamp a parasitic exception tag.
        let throwable =
            e.ty.peel_class_id()
                .is_some_and(|id| self.program.class_is_throwable(id));
        if !throwable {
            let name = name_chain.first().cloned().unwrap_or_default();
            self.errors
                .push(SemanticError::throw_non_exception(&name, e.span));
            return;
        }
        if !id_chain.is_empty() && !is_covered_chain(&id_chain, self.own, &self.catch_stack) {
            let name = name_chain.first().cloned().unwrap_or_default();
            self.errors
                .push(SemanticError::unhandled_thrown_checked(&name, e.span));
        }
    }

    /// `true` iff `ty` peels to a class that derives from one of the
    /// stdlib throwable roots. Non-class types (`i32`, tuples, …)
    /// also return `true` here so the caller's "is_some && !throwable"
    /// shape only fires on classes — non-class catch types are
    /// reported elsewhere.
    fn type_is_throwable(&self, ty: &HirType) -> bool {
        match ty.peel_class_id() {
            Some(id) => self.program.class_is_throwable(id),
            // A non-class type is never a catch/throw target — the type system
            // rejects it earlier. Return `true` so the caller's filter fires only
            // on classes that fail throwability.
            None => true,
        }
    }

    /// Map a [`HirCallTarget`] to the [`FunctionId`] backing it
    /// when the callee carries a checked-throws clause we can
    /// inspect. Returns `None` for `Builtin` / `Lambda` / `Import`
    /// (no static signature) or when the requested method index
    /// is out of range — those targets behave as throws-free.
    fn callee_fid(&self, target: &HirCallTarget) -> Option<FunctionId> {
        handle_origins::call_fid(self.program, self.indices, target)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use axle_hir::TypeId;

    use super::is_covered_chain;
    use crate::error::ErrorCode;
    use crate::tests::analyze_code_recovering;

    const BOOM: &str = "use std::lang::IllegalStateException;\n\
                        fn boom(v : i32) : i32 ! IllegalStateException {\n\
                            if (v > 0) { throw IllegalStateException(\"x\"); }\n\
                            return v;\n\
                        }\n\
                        async fn later(v : i32) : i32 ! IllegalStateException {\n\
                            await Async::sleep(0);\n\
                            return boom(v);\n\
                        }\n";

    fn e0005_count(body: &str) -> usize {
        let (_hir, errors) = analyze_code_recovering(&format!("{BOOM}{body}"));
        errors.iter().filter(|e| e.code == ErrorCode::E0005).count()
    }

    /// The task raises where its handle is awaited, so a `try` around the
    /// `await` alone covers it — the launch outside the `try` is not charged.
    #[test]
    fn test_exception_check_try_around_the_await_covers_a_spawned_throw() {
        let body = "fn main() : i32 {\n\
                        let mut f : Future<i32> = spawn boom(1);\n\
                        try { return await f; } catch e : IllegalStateException { return 0; }\n\
                    }\n";
        assert_eq!(e0005_count(body), 0);
    }

    /// The await outside any `try` of a function declaring nothing is the
    /// unhandled site, whatever covered the launch.
    #[test]
    fn test_exception_check_await_outside_the_launching_try_emits_e0005() {
        let body = "fn main() : i32 {\n\
                        let mut f : Future<i32>;\n\
                        try { f = spawn boom(0); } catch e : IllegalStateException { f = spawn boom(-1); }\n\
                        return await f;\n\
                    }\n";
        assert_eq!(e0005_count(body), 1);
    }

    /// A handle returned out of the `try` that launched it raises in the
    /// caller, out of the `catch`'s reach: the function must declare it — for a
    /// task and for an `async fn` call alike.
    #[test]
    fn test_exception_check_handle_returned_out_of_its_try_emits_e0005() {
        let body = "fn task() : Future<i32> {\n\
                        try { let mut f : Future<i32> = spawn boom(1); return f; }\n\
                        catch e : IllegalStateException { }\n\
                        return spawn boom(0);\n\
                    }\n\
                    fn machine() : Future<i32> {\n\
                        try { let mut f : Future<i32> = later(1); return f; }\n\
                        catch e : IllegalStateException { }\n\
                        return later(0);\n\
                    }\n\
                    fn main() : i32 { return 0; }\n";
        assert_eq!(e0005_count(body), 4);
    }

    /// A function declaring what its returned handle may raise is the
    /// `HttpClient::getAsync` shape, and is clean.
    #[test]
    fn test_exception_check_handle_returned_under_a_declared_set_is_clean() {
        let body = "fn task() : Future<i32> ! IllegalStateException {\n\
                        return spawn boom(1);\n\
                    }\n\
                    fn main() : i32 ! IllegalStateException { return await task(); }\n";
        assert_eq!(e0005_count(body), 0);
    }

    /// Build an id-chain from raw `TypeId` numbers (most-derived first),
    /// the shape `thrown_chains` produces for its id projection.
    fn ids(items: &[u32]) -> Vec<TypeId> {
        items.iter().map(|n| TypeId::new(*n)).collect()
    }

    /// Build an id-set from raw `TypeId` numbers, the shape a `throws`
    /// set / catch frame carries.
    fn id_set(items: &[u32]) -> HashSet<TypeId> {
        items.iter().map(|n| TypeId::new(*n)).collect()
    }

    // Stable ids used by the coverage tests, mirroring a hierarchy
    // `FileNotFoundException(12) → IOException(10) → Exception(11)`.
    const IO_EXCEPTION: u32 = 10;
    const EXCEPTION: u32 = 11;
    const FILE_NOT_FOUND: u32 = 12;
    const PARSE_EXCEPTION: u32 = 13;
    const SOCKET_EXCEPTION: u32 = 14;

    /// A throw covered by the enclosing function's `throws` set (by id)
    /// is covered — no E0005.
    #[test]
    fn test_is_covered_chain_own_throws_covers() {
        let chain = ids(&[IO_EXCEPTION]);
        let own = id_set(&[IO_EXCEPTION]);
        assert!(is_covered_chain(&chain, &own, &[]));
    }

    /// A throw covered by an active `catch` frame (by id) is covered.
    #[test]
    fn test_is_covered_chain_catch_frame_covers() {
        let chain = ids(&[IO_EXCEPTION]);
        let stack = vec![id_set(&[IO_EXCEPTION])];
        assert!(is_covered_chain(&chain, &HashSet::new(), &stack));
    }

    /// Catching a *parent* in the chain covers the thrown child — the
    /// coverage is polymorphic upward. `throw FileNotFoundException`
    /// (id-chain `[12, 10, 11]`) is covered by `catch e : Exception`.
    #[test]
    fn test_is_covered_chain_parent_catch_covers_child() {
        let chain = ids(&[FILE_NOT_FOUND, IO_EXCEPTION, EXCEPTION]);
        let stack = vec![id_set(&[EXCEPTION])];
        assert!(is_covered_chain(&chain, &HashSet::new(), &stack));
    }

    /// Neither the `throws` set nor any catch frame names an id in the
    /// chain — the throw is uncovered, so E0005 would fire.
    #[test]
    fn test_is_covered_chain_no_handler_is_uncovered() {
        let chain = ids(&[IO_EXCEPTION, EXCEPTION]);
        let stack = vec![id_set(&[PARSE_EXCEPTION])];
        assert!(!is_covered_chain(
            &chain,
            &id_set(&[SOCKET_EXCEPTION]),
            &stack
        ));
    }

    /// Catching the *child* does NOT cover a thrown parent — coverage
    /// is not polymorphic downward. A bare `Exception` id-chain is not
    /// covered by `catch e : IOException`.
    #[test]
    fn test_is_covered_chain_child_catch_does_not_cover_parent() {
        let chain = ids(&[EXCEPTION]);
        let stack = vec![id_set(&[IO_EXCEPTION])];
        assert!(!is_covered_chain(&chain, &HashSet::new(), &stack));
    }

    /// The aliasing hole this id-based coverage closes: two distinct
    /// exception classes sharing a simple name live at distinct ids. A
    /// `catch` frame holding the id of crate-A's `Foo` (id 20) does NOT
    /// cover a throw whose id-chain is crate-B's `Foo` (id 21), even
    /// though both are named `Foo`.
    #[test]
    fn test_is_covered_chain_same_name_distinct_id_not_covered() {
        let crate_b_foo = ids(&[21]);
        let stack = vec![id_set(&[20])];
        assert!(!is_covered_chain(&crate_b_foo, &HashSet::new(), &stack));
    }
}
