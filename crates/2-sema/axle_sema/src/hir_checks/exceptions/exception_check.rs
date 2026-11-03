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
//! It holds for every throwable, `RuntimeException` and `Error` families
//! included, on both sides of the stdlib seam: a function's `!` set is its
//! complete contract.
//!
//! Covers `Function`, `Method` and `Constructor` targets, the constructor an
//! allocation runs and the base constructor a `super(args)` runs. `Builtin`,
//! `Lambda` and `Import` targets carry no static error set.
//!
//! A `spawn f()` or a call to an `async fn` charges nothing at the launch: the
//! callee's set travels with the `Future` handle (`handle_origins`).
//!
//! ## Coverage is decided by `TypeId`, aligned with codegen's catch
//!
//! Coverage is decided by **`TypeId`** membership (`ThrownChain::is_covered`
//! over the thrown class's `base` id-chain), the identity model codegen's
//! `catch` dispatch uses (`HirProgram::catch_closure`). Keying on the id keeps
//! two exception classes sharing a simple name across crates from covering one
//! another, so sema cannot diverge from codegen; see
//! `tests/samples/compile_pass/exceptions/user_subtype_stdlib_caught_by_parent.axle`.
//!
//! A `HirVisit` that overrides only the arms needing custom logic: `TryCatch`
//! (catch-frame push/pop), `SuperCall`, `Call` and the allocation variants.

use std::collections::HashSet;

use axle_diagnostics::Span;
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{
    naming, FunctionId, HirCallTarget, HirExpr, HirExprKind, HirProgram, HirStmt, HirStmtKind,
    HirType, HirTypeDef, SpawnRuntime, TypeId, TypeIndices,
};

mod throwable_operands;

use crate::error::SemanticError;
use crate::hir_checks::concurrency::handle_origins::{
    carries_handle, CalleeResolver, HandleOrigins,
};
use crate::hir_checks::harness;

// The identity questions live in `axle_hir`, where the call-fact builder asks
// the same two about a call site.
pub(in crate::hir_checks) use axle_hir::query::exception_coverage::user_facing_callee;

/// Entry point — called by `build_with_ctx` after the HIR is built.
pub(crate) fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    let indices = TypeIndices::compute(program);
    harness::for_each_user_function(program, errors, |f, errors| {
        // The own `!` set as `TypeIds`, so a same-named class from another crate cannot alias it.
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
            // `super(args)` is a statement, so neither the `Call` nor the allocation
            // arms see it; without this a derived constructor relays a checked
            // exception unattested. Codegen's callee comes from two tables
            // (`method_tables`, then the constructor index), so a `None` here is
            // not "no body runs".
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
            // `new Foo(args)` is an allocation, not a `Constructor` call; without
            // this its checked `!` set is bypassed at every `new` site.
            HirExprKind::HeapAlloc(_)
            | HirExprKind::StackAlloc(_)
            | HirExprKind::SharedAlloc(_)
            | HirExprKind::ArenaAlloc(_) => {
                // The constructor the lowering resolved for this site. The class-level
                // edge reaches only the *first* constructor, so a throwing overload
                // behind it would go unattested. A class with no constructor of its
                // own carries no stamp; only then is the ancestor's read.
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
    /// The try body sees the catch set; the catch bodies and `finally` are walked
    /// **after** popping it, since their own clauses do not protect them: a
    /// re-throw inside `catch e : IOException` goes to an outer catch or the
    /// function's `!` set.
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

    /// Resolve `fid`'s declared `!` set and run the coverage check. The set and
    /// name are cloned so the loop can borrow `self` mutably.
    fn check_callee_throws(&mut self, fid: FunctionId, span: Span, site: ChargeSite) {
        let Some(callee) = self.program.try_function(fid) else {
            return;
        };
        let throws = callee.throws.clone();
        // A call rewritten to the shared trait dispatcher still reads as the
        // source call it replaced: its name is `Trait.method` there.
        let callee_name = match naming::trait_call_parts(&callee.name) {
            Some((trait_name, method)) => format!("{trait_name}.{method}"),
            None => callee.name.clone(),
        };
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
        for fid in self.origins.minters(&self.callees(), handle) {
            self.check_callee_throws(fid, span, ChargeSite::Consumed);
        }
    }

    /// Charge, against the function's own `!` set, the launches a handle
    /// held in `value` was minted by, when `value` leaves the frame.
    fn charge_leaving(&mut self, value: &HirExpr) {
        if !carries_handle(&value.ty) {
            return;
        }
        for fid in self.origins.minters(&self.callees(), value) {
            self.check_callee_throws(fid, value.span, ChargeSite::Leaving);
        }
    }

    fn charge_each_leaving(&mut self, values: &[HirExpr]) {
        for value in values {
            self.charge_leaving(value);
        }
    }

    /// A trait-typed call has no single static callee, but the contract's `!` set
    /// is the union every implementer must honour; checking it keeps a checked
    /// exception from crossing the call unhandled.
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

    /// Every exception in a declared `!` set must be caught by an active frame
    /// or declared in the function's own `!` set (the own set alone where a
    /// handle leaves the function). One rule for every callee path.
    fn check_throws_set(
        &mut self,
        throws: &[HirType],
        callee_name: &str,
        span: Span,
        site: ChargeSite,
    ) {
        for thrown in throws {
            let Some(name) = self.program.exception_name(thrown) else {
                continue;
            };
            // Polymorphic match: `catch (Exception e)` covers any subclass, so match
            // at every level of `thrown`'s base chain. One id-chain drives coverage
            // and the checked-family verdict. The reported name is the callee's.
            let chain = self.program.thrown_chain(thrown);
            let frames: &[HashSet<TypeId>] = match site {
                ChargeSite::Call | ChargeSite::Consumed => &self.catch_stack,
                ChargeSite::Leaving => &[],
            };
            if chain.is_covered(self.own, frames) {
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

    /// The coverage check for the constructor `new Foo()` runs. A stdlib handle
    /// class registers its `_new` under its mangled symbol, which the ctor index
    /// misses; `ClassFacts::handle_ctor` names it, and reading it keeps its
    /// declared `!` set from crossing `new Foo()` unattested.
    fn check_ctor_throws(&mut self, class: TypeId, span: Span) {
        if let Some(fid) = self.callees().ctor_fid(class) {
            self.check_callee_throws(fid, span, ChargeSite::Call);
        }
    }

    /// The immediate base's constructor for an unresolved `super(…)` site: the
    /// base alone, since a climb would attest a callee no call names. A node
    /// reaching here already has its refusal reported; this keeps the verdict
    /// independent of which error a caller reads first.
    fn enclosing_base_ctor(&self) -> Option<FunctionId> {
        let base = (*self.indices.class_bases.get(&self.enclosing_class?)?)?;
        self.indices.constructor(base)
    }

    fn callees(&self) -> CalleeResolver<'_, 'a> {
        CalleeResolver {
            program: self.program,
            indices: self.indices,
        }
    }

    /// The [`FunctionId`] backing a [`HirCallTarget`], or `None` for `Builtin` /
    /// `Lambda` / `Import` or an out-of-range method index, which behave as
    /// throws-free.
    fn callee_fid(&self, target: &HirCallTarget) -> Option<FunctionId> {
        self.callees().call_fid(target)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use axle_hir::query::exception_coverage::ThrownChain;
    use axle_hir::TypeId;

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

    /// `throw make()` where `make` itself declares the thrown class: the throw
    /// and the call are one uncovered requirement, not two. One E0005, at the
    /// call's span (the callee's name is the actionable half).
    #[test]
    fn test_exception_check_throw_of_a_declaring_call_reports_once() {
        let body = "fn make() : IllegalStateException ! IllegalStateException {\n\
                        return new IllegalStateException(\"x\");\n\
                    }\n\
                    fn main() : i32 {\n\
                        throw make();\n\
                    }\n";
        assert_eq!(e0005_count(body), 1);
    }

    /// The callee's *other* declared exception still needs its own coverage:
    /// dropping the duplicate must not drop the set.
    #[test]
    fn test_exception_check_throw_of_a_call_still_charges_its_other_exception() {
        let body = "exception Other {}\n\
                    fn make() : IllegalStateException ! IllegalStateException, Other {\n\
                        return new IllegalStateException(\"x\");\n\
                    }\n\
                    fn main() : i32 {\n\
                        throw make();\n\
                    }\n";
        assert_eq!(e0005_count(body), 2);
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
    /// the shape `HirProgram::thrown_chain` produces for its id projection.
    fn ids(items: &[u32]) -> ThrownChain {
        ThrownChain {
            ids: items.iter().map(|n| TypeId::new(*n)).collect(),
            names: Vec::new(),
        }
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
        assert!(chain.is_covered(&own, &[]));
    }

    /// A throw covered by an active `catch` frame (by id) is covered.
    #[test]
    fn test_is_covered_chain_catch_frame_covers() {
        let chain = ids(&[IO_EXCEPTION]);
        let stack = vec![id_set(&[IO_EXCEPTION])];
        assert!(chain.is_covered(&HashSet::new(), &stack));
    }

    /// Catching a *parent* in the chain covers the thrown child — the
    /// coverage is polymorphic upward. `throw FileNotFoundException`
    /// (id-chain `[12, 10, 11]`) is covered by `catch e : Exception`.
    #[test]
    fn test_is_covered_chain_parent_catch_covers_child() {
        let chain = ids(&[FILE_NOT_FOUND, IO_EXCEPTION, EXCEPTION]);
        let stack = vec![id_set(&[EXCEPTION])];
        assert!(chain.is_covered(&HashSet::new(), &stack));
    }

    /// Neither the `throws` set nor any catch frame names an id in the
    /// chain — the throw is uncovered, so E0005 would fire.
    #[test]
    fn test_is_covered_chain_no_handler_is_uncovered() {
        let chain = ids(&[IO_EXCEPTION, EXCEPTION]);
        let stack = vec![id_set(&[PARSE_EXCEPTION])];
        assert!(!chain.is_covered(&id_set(&[SOCKET_EXCEPTION]), &stack));
    }

    /// Catching the *child* does NOT cover a thrown parent — coverage
    /// is not polymorphic downward. A bare `Exception` id-chain is not
    /// covered by `catch e : IOException`.
    #[test]
    fn test_is_covered_chain_child_catch_does_not_cover_parent() {
        let chain = ids(&[EXCEPTION]);
        let stack = vec![id_set(&[IO_EXCEPTION])];
        assert!(!chain.is_covered(&HashSet::new(), &stack));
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
        assert!(!crate_b_foo.is_covered(&HashSet::new(), &stack));
    }
}
