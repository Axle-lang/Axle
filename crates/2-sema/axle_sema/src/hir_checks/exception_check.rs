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
//! Under the **strict** model (user code) this holds for *every*
//! throwable — `RuntimeException` / `Error` families included. Under the
//! **lenient** model (stdlib) only the checked families
//! (`IOException` / `ParseException` / …) are policed; the unchecked
//! families propagate freely. See [`HirProgram::strict_error_model`].
//!
//! Covers `HirCallTarget::Function`, `Method`, and `Constructor`
//! (a throwing constructor declares its set with `constructor(...) ! X`).
//! `Builtin`, `Lambda`, and `Import` targets carry no static error set.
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
//! cannot diverge from codegen's id-based dispatch. The *checked-family*
//! classification (`is_checked`) walks the same id chain and asks each level
//! whether it declared `@checked`, so it is decided by the exception's author
//! rather than by a name the compiler happened to know. A user
//! exception subtyping a stdlib exception and caught by a parent exercises
//! the id alignment — see
//! `tests/samples/compile_pass/exceptions/user_subtype_stdlib_caught_by_parent.axle`.
//!
//! Implemented as a `HirVisit`: recursion into sub-expressions /
//! sub-blocks is delegated to `walk_hir_*`; only the two arms that
//! need custom logic (`HirStmtKind::TryCatch` for stack push/pop and
//! `HirExprKind::Call` for coverage checking) are overridden.

use crate::error::SemanticError;
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{
    FunctionId, HirCallTarget, HirExpr, HirExprKind, HirProgram, HirStmt, HirStmtKind, HirType,
    HirTypeDef, TypeId, TypeIndices,
};
use std::collections::HashSet;

// The identity questions this walk asks live beside it; re-exported so a
// consumer names one module rather than two halves of one subject.
pub(super) use super::exception_taxonomy::{
    is_checked, is_covered_chain, thrown_chains, thrown_name_chain, type_name, user_facing_callee,
};

/// Entry point — called by `build_with_ctx` after the HIR is built.
pub(crate) fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    let indices = TypeIndices::compute(program);
    super::harness::for_each_user_function(program, errors, |f, errors| {
        // The function's own `!` set, as the `TypeId` of each declared
        // exception class — coverage is decided by id, not simple name,
        // so a same-named class from another crate cannot alias it.
        let own: HashSet<TypeId> = f.throws.iter().filter_map(|t| t.peel_class_id()).collect();

        let mut visitor = ExceptionVisitor {
            program,
            indices: &indices,
            own: &own,
            catch_stack: Vec::new(),
            strict: program.strict_error_model,
            errors,
        };
        visitor.visit_block(&f.body);
    });
}

struct ExceptionVisitor<'a> {
    program: &'a HirProgram,
    indices: &'a TypeIndices<'a>,
    own: &'a HashSet<TypeId>,
    catch_stack: Vec<HashSet<TypeId>>,
    /// Strict model (user code): EVERY thrown / propagated throwable
    /// must be declared in the enclosing `!` set or caught — there is no
    /// unchecked exemption. Off for the stdlib path, which keeps the
    /// lenient "only checked exceptions need declaring" rule.
    strict: bool,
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
            _ => walk_hir_stmt(self, stmt),
        }
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::Call(c) => {
                if let Some(fid) = self.callee_fid(&c.target) {
                    self.check_callee_throws(fid, expr.span);
                } else if let HirCallTarget::TraitMethod {
                    trait_id,
                    method_index,
                } = c.target
                {
                    self.check_trait_method_throws(trait_id, method_index, expr.span);
                }
            }
            // `new Foo(args)` lowers to an allocation expression, not a
            // `HirCallTarget::Constructor`, so the `Call` arm never sees
            // it. Resolve `Foo`'s ctor and run the same coverage check —
            // otherwise a constructor's checked `!` set is silently
            // bypassed at every `new` site.
            HirExprKind::HeapAlloc(a)
            | HirExprKind::StackAlloc(a)
            | HirExprKind::SharedAlloc(a) => self.check_ctor_throws(a.ty, expr.span),
            HirExprKind::ArenaAlloc(a) => self.check_ctor_throws(a.ty, expr.span),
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
    fn check_callee_throws(&mut self, fid: FunctionId, span: axle_diagnostics::Span) {
        let Some(callee) = self.program.functions.get(fid.0 as usize) else {
            return;
        };
        let throws = callee.throws.clone();
        let callee_name = callee.name.clone();
        self.check_throws_set(&throws, &callee_name, span);
    }

    /// A call through a trait-typed receiver has no single static callee, but
    /// the trait *contract* declares the method's `!` set — the union every
    /// implementer must honour. Checking it keeps a checked exception from
    /// crossing a trait-typed call unhandled (total non-silence), though the
    /// concrete body is selected only at runtime by `__type_id`.
    fn check_trait_method_throws(
        &mut self,
        trait_id: TypeId,
        method_index: u32,
        span: axle_diagnostics::Span,
    ) {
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
        self.check_throws_set(&throws, &callee_name, span);
    }

    /// Coverage check for every exception in a declared `!` throws set: each
    /// must be caught by an active frame or declared in the enclosing
    /// function's own `!` set. Shared by the direct-call / `new` paths and the
    /// trait-dispatch path, so one rule governs static and dynamic callees.
    fn check_throws_set(
        &mut self,
        throws: &[HirType],
        callee_name: &str,
        span: axle_diagnostics::Span,
    ) {
        for thrown in throws {
            let Some(name) = type_name(self.program, thrown) else {
                continue;
            };
            // Match the thrown class against the catch / throws set
            // polymorphically — `catch (Exception e)` covers any
            // subclass of `Exception`, mirroring the standard
            // semantics. Walks `thrown`'s class `base` chain so a deep
            // hierarchy (`FileNotFoundException → IOException → Exception`) is
            // matched at any level. The id-chain drives both coverage and the
            // checked-family verdict, so the two cannot disagree about which
            // class they are talking about. The name this call's diagnostic
            // reports comes from the callee's declared throws, not from here.
            let (id_chain, _) = thrown_chains(self.program, thrown);
            // Under the lenient (stdlib) model, unchecked exceptions
            // (`RuntimeException` / `Error` family) propagate silently.
            // Under the strict model every declared exception of the
            // callee must be covered here.
            if !self.strict && !is_checked(self.program, &id_chain) {
                continue;
            }
            if !is_covered_chain(&id_chain, self.own, &self.catch_stack) {
                self.errors
                    .push(SemanticError::unhandled_exception_from_call(
                        user_facing_callee(callee_name),
                        &name,
                        span,
                    ));
            }
        }
    }

    /// Resolve the constructor of the class allocated by `new Foo()` and
    /// run the same coverage check as a direct call to it. A class
    /// without a registered ctor (no throwing constructor) is a no-op.
    fn check_ctor_throws(&mut self, class: TypeId, span: axle_diagnostics::Span) {
        if let Some(fid) = self.indices.constructors.get(&class).copied() {
            self.check_callee_throws(fid, span);
        }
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
    /// E0014-class (reported here as `throw_non_exception`); a throwable
    /// that the strict model — or the lenient model's checked families —
    /// requires must be declared in the enclosing `!` set or caught.
    fn check_throw(&mut self, e: &HirExpr) {
        // One walk yields both chains: the name-chain feeds `is_checked`
        // and the diagnostic display name; the id-chain (codegen-aligned)
        // decides coverage.
        let (id_chain, name_chain) = thrown_chains(self.program, &e.ty);
        // A throw site requires an ACTUAL throwable class: peel to a class id
        // and confirm it derives from a stdlib throwable root. Stricter than the
        // shared `type_is_throwable` (whose `None => true` exists only for the
        // catch-target path, so a non-class catch target is not double-reported)
        // — a pointer-like non-class value (`Shared<i32>`, `Borrow<String>`, an
        // owned array) clears the upstream `is_pointer_like` throw gate but peels
        // to `None`; delegating here would wrongly accept it and stamp a
        // parasitic exception tag (a miscompile).
        let throwable =
            e.ty.peel_class_id()
                .is_some_and(|id| self.program.class_is_throwable(id));
        if !throwable {
            let name = name_chain.first().cloned().unwrap_or_default();
            self.errors
                .push(SemanticError::throw_non_exception(&name, e.span));
            return;
        }
        if !id_chain.is_empty()
            && (self.strict || is_checked(self.program, &id_chain))
            && !is_covered_chain(&id_chain, self.own, &self.catch_stack)
        {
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
            // A non-class type (`i32`, `bool`, a tuple, …) is never a
            // catch/throw target; the type system rejects those before
            // this check runs. Return `true` so the caller's
            // `!type_is_throwable` filter fires only on classes that fail
            // throwability, never on a non-class shape.
            None => true,
        }
    }

    /// Map a [`HirCallTarget`] to the [`FunctionId`] backing it
    /// when the callee carries a checked-throws clause we can
    /// inspect. Returns `None` for `Builtin` / `Lambda` / `Import`
    /// (no static signature) or when the requested method index
    /// is out of range — those targets behave as throws-free.
    fn callee_fid(&self, target: &HirCallTarget) -> Option<FunctionId> {
        match target {
            // O(1) ctor index (a `Constructor` has no positional method
            // slot the shared resolver indexes).
            HirCallTarget::Constructor(class) => self.indices.constructors.get(class).copied(),
            // `Function` / `Method` (+ everything else → `None`, incl. a
            // trait call whose throws-clause is a union resolved at the
            // dispatch table) route through the canonical resolver.
            _ => self.program.resolve_call_fid(target),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{is_checked, is_covered_chain};
    use axle_diagnostics::Span;
    use axle_hir::{HirProgram, HirTypeDef, TypeId};
    use std::collections::HashSet;

    fn sp() -> Span {
        Span::new(0, 1)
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

    /// A throw chain whose root declared `@checked` is checked — the caller
    /// must catch it or declare it.
    #[test]
    fn test_is_checked_chain_reaching_a_checked_root_is_checked() {
        let (program, chain) = checked_family();
        assert!(is_checked(&program, &chain));
    }

    /// The same chain with the root's stamp cleared is **not** checked. The
    /// pair is the whole point: nothing about the shape of these two programs
    /// differs, so a verdict read from anything but the stamp would answer the
    /// same for both.
    #[test]
    fn test_is_checked_chain_without_a_checked_root_is_unchecked() {
        let (program, chain) = unchecked_family();
        assert!(!is_checked(&program, &chain));
    }

    /// An empty chain (a non-class throw) is unchecked — the coverage rule
    /// governs the checked families only.
    #[test]
    fn test_is_checked_empty_chain_is_unchecked() {
        let (program, _) = unchecked_family();
        assert!(!is_checked(&program, &[]));
    }

    /// `Derived : Root`, with `Root` declaring `@checked`. Returns the program
    /// and the id chain most-derived first, the shape `thrown_chains` produces.
    fn checked_family() -> (HirProgram, Vec<TypeId>) {
        exception_family(true)
    }

    /// The same hierarchy with no `@checked` anywhere.
    fn unchecked_family() -> (HirProgram, Vec<TypeId>) {
        exception_family(false)
    }

    fn exception_family(root_is_checked: bool) -> (HirProgram, Vec<TypeId>) {
        let mut p = HirProgram::default();
        let root = p.push_type(HirTypeDef::Exception {
            name: "Root".into(),
            base: None,
            traits: Vec::new(),
            fields: Vec::new(),
            methods: Vec::new(),
            checked: root_is_checked,
            span: sp(),
        });
        let derived = p.push_type(HirTypeDef::Exception {
            name: "Derived".into(),
            base: Some(root),
            traits: Vec::new(),
            fields: Vec::new(),
            methods: Vec::new(),
            // A subclass never restates the verdict: it inherits it.
            checked: false,
            span: sp(),
        });
        (p, vec![derived, root])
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
