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
//! ## Invariant — name-based coverage must stay equivalent to id-based catch
//!
//! Coverage is decided here by *name* membership
//! (`axle_hir::naming::CHECKED_EXCEPTION_NAMES`, `is_covered_chain`), while
//! codegen decides *catch* by a `TypeId` subclass closure
//! (`HirProgram::catch_closure`, seeded by `hir_analyses::subclass_closure`).
//! These two identity models must stay equivalent: the id-based throwable
//! gate runs upstream of the name match for both `throw` and `catch`, and
//! cross-module id divergence is reconciled at the runtime `throw` boundary.
//! A user exception subtyping a stdlib exception and caught by a parent
//! exercises that alignment — see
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

/// Entry point — called by `build_with_ctx` after the HIR is built.
pub(crate) fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    let indices = TypeIndices::compute(program);
    for f in program.iter_user_functions() {
        let own: HashSet<String> = f
            .throws
            .iter()
            .filter_map(|t| type_name(program, t))
            .collect();

        let mut visitor = ExceptionVisitor {
            program,
            indices: &indices,
            own: &own,
            catch_stack: Vec::new(),
            strict: program.strict_error_model,
            errors,
        };
        visitor.visit_block(&f.body);
    }
}

struct ExceptionVisitor<'a> {
    program: &'a HirProgram,
    indices: &'a TypeIndices<'a>,
    own: &'a HashSet<String>,
    catch_stack: Vec<HashSet<String>>,
    /// Strict model (user code): EVERY thrown / propagated throwable
    /// must be declared in the enclosing `!` set or caught — there is no
    /// unchecked exemption. Off for the stdlib path, which keeps the
    /// lenient "only checked exceptions need declaring" rule.
    strict: bool,
    errors: &'a mut Vec<SemanticError>,
}

impl<'a> HirVisit for ExceptionVisitor<'a> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::TryCatch(tc) = &stmt.kind {
            // Catch targets must derive from `Exception` — covers bare
            // user classes (`catch e : MyData`) and bare names that
            // shadow a stdlib exception (`catch e : EOFException` for
            // a user `class EOFException {}` without `extends`).
            // Codegen's dispatch table would silently never match
            // otherwise.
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
            // Push the set of exception class names the try covers and
            // walk ONLY the try body with that set visible to
            // `visit_expr`, then pop.
            let caught: HashSet<String> = tc
                .catches
                .iter()
                .flat_map(|c| &c.exception_types)
                .filter_map(|ty| type_name(self.program, ty))
                .collect();
            self.catch_stack.push(caught);
            walk_hir_block(self, &tc.try_block);
            self.catch_stack.pop();
            // A catch body is NOT protected by its own try's catch
            // clauses: an `IOException` re-thrown (or a `throws
            // IOException` callee invoked) inside `catch e : IOException`
            // is not re-caught by that same handler — it propagates to
            // an OUTER catch or the enclosing function's `throws`
            // clause. The finally block runs outside the protected
            // region for the same reason. Walk both only after popping
            // this try's frame.
            for c in &tc.catches {
                walk_hir_block(self, &c.body);
            }
            if let Some(finally_block) = &tc.finally_block {
                walk_hir_block(self, finally_block);
            }
            return;
        }
        // `throw expr` — coverage check on the thrown exception's type.
        // Under the strict model EVERY throwable must be declared in the
        // enclosing `!` set or caught; under the lenient (stdlib) model
        // only the checked families (`IOException` / `ParseException` /
        // …) do, the `RuntimeException` / `Error` families being exempt.
        if let HirStmtKind::Throw(t) = &stmt.kind {
            let e = &t.value;
            let chain = thrown_name_chain(self.program, &e.ty);
            if !self.type_is_throwable(&e.ty) {
                let name = chain.first().cloned().unwrap_or_default();
                self.errors
                    .push(SemanticError::throw_non_exception(&name, e.span));
                walk_hir_stmt(self, stmt);
                return;
            }
            if !chain.is_empty()
                && (self.strict || is_checked(&chain))
                && !is_covered_chain(&chain, self.own, &self.catch_stack)
            {
                let name = chain.first().cloned().unwrap_or_default();
                self.errors
                    .push(SemanticError::unhandled_thrown_checked(&name, e.span));
            }
            walk_hir_stmt(self, stmt);
            return;
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Call(c) = &expr.kind {
            if let Some(fid) = self.callee_fid(&c.target) {
                if let Some(callee) = self.program.functions.get(fid.0 as usize) {
                    for thrown in &callee.throws {
                        if let Some(name) = type_name(self.program, thrown) {
                            // Match the thrown class against the catch
                            // / throws set polymorphically — `catch
                            // (Exception e)` covers any subclass of
                            // `Exception`, mirroring the standard semantics.
                            // Walks `thrown`'s class `base` chain via
                            // `type_id_of_thrown` so a deep hierarchy
                            // (`IOException → Exception → Throwable`)
                            // is matched at any level.
                            let chain = thrown_name_chain(self.program, thrown);
                            // Under the lenient (stdlib) model, unchecked
                            // exceptions (`RuntimeException` / `Error`
                            // family) propagate silently. Under the
                            // strict model every declared exception of
                            // the callee must be covered here.
                            if !self.strict && !is_checked(&chain) {
                                continue;
                            }
                            if !is_covered_chain(&chain, self.own, &self.catch_stack) {
                                self.errors
                                    .push(SemanticError::unhandled_exception_from_call(
                                        &callee.name,
                                        &name,
                                        expr.span,
                                    ));
                            }
                        }
                    }
                }
            }
        }
        walk_hir_expr(self, expr);
    }
}

impl<'a> ExceptionVisitor<'a> {
    /// `true` iff `ty` peels to a class that derives from one of the
    /// stdlib throwable roots. Non-class types (`i32`, tuples, …)
    /// also return `true` here so the caller's "is_some && !throwable"
    /// shape only fires on classes — non-class catch types are
    /// reported elsewhere.
    fn type_is_throwable(&self, ty: &HirType) -> bool {
        match ty.peel_class_id() {
            Some(id) => self.program.class_is_throwable(id),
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
            HirCallTarget::Function(fid) => Some(*fid),
            HirCallTarget::Method { class, method } => {
                if let HirTypeDef::Class { methods, .. } = self.program.type_def(*class) {
                    methods.get(method.0 as usize).copied()
                } else {
                    None
                }
            }
            HirCallTarget::Constructor(class) => self.indices.constructors.get(class).copied(),
            // An interface call has no single static callee — its
            // checked-throws clause is the union over implementors,
            // resolved when the dispatch table lands. No static
            // signature to inspect here.
            HirCallTarget::InterfaceMethod { .. } => None,
            HirCallTarget::Builtin(_)
            | HirCallTarget::VectorBuiltin { .. }
            | HirCallTarget::Lambda(_)
            | HirCallTarget::Import(_) => None,
        }
    }
}

/// Walk the `thrown` exception's class `base` chain and collect every
/// ancestor's class name (most-derived first). Used by
/// `is_covered_chain` so `throw IOException` is matched by a
/// `catch e : Exception` clause higher up the hierarchy, and by the
/// error-set validation so a checked/unchecked verdict can be reached
/// off a declared `!` type. A free function (it reads only `program`)
/// so both the visitor and the per-function `!` scan share it.
fn thrown_name_chain(program: &HirProgram, thrown: &HirType) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = thrown.peel_class_id();
    let mut depth = 0;
    while let Some(id) = cur {
        // Same depth cap as `assignability::is_subclass_of`
        // to keep a malformed HIR from spinning forever.
        if depth > axle_common::limits::MAX_INHERITANCE_DEPTH {
            break;
        }
        depth += 1;
        if let Some(name) = class_name(program, id) {
            out.push(name);
        }
        cur = match program.type_def(id) {
            HirTypeDef::Class { base: Some(b), .. } => Some(*b),
            _ => None,
        };
    }
    out
}

/// `true` iff the exception identified by `chain` (most-derived
/// first) is **checked** per Axle's exception-family rules.
///
/// Only the `IOException` / `ParseException` / `InterruptedException`
/// families are checked; everything else — `RuntimeException`
/// descendants, `Error` descendants, and user-defined classes that
/// don't inherit from any of the checked roots — is unchecked.
/// Consulted only on the lenient (stdlib) path; user code is strict,
/// where every throwable must be declared or caught regardless.
///
/// Stdlib-synthesised classes don't carry their `base` link, so
/// the membership is decided by name match on the entire chain
/// rather than reachable-from-root walking. User-declared
/// subclasses contribute their `base` chain (`thrown_name_chain`),
/// so `class MyIo extends IOException { }` is also treated as
/// checked.
fn is_checked(chain: &[String]) -> bool {
    if chain.is_empty() {
        return false;
    }
    chain
        .iter()
        .any(|n| axle_hir::naming::CHECKED_EXCEPTION_NAMES.contains(&n.as_str()))
}

/// `true` iff any name in `chain` (the thrown class plus every
/// ancestor) appears in the function's own `throws` set or in any
/// active `catch` frame. Polymorphic upward:
/// catching the parent covers every descendant, but catching the
/// child does NOT cover the parent.
fn is_covered_chain(
    chain: &[String],
    own: &HashSet<String>,
    catch_stack: &[HashSet<String>],
) -> bool {
    chain
        .iter()
        .any(|n| own.contains(n) || catch_stack.iter().any(|frame| frame.contains(n)))
}

/// Map a `HirType` representing an exception type to the class name
/// that appears in throws / catches. Peels through HeapOwned /
/// HeapShared / Borrow / Nullable / ArenaRef wrappers that sema
/// sometimes adds around the underlying `User(TypeId)` so a
/// `throws SomeException?` clause matches a `catch e : SomeException`
/// shape (L02 in `.claude/docs/limitations.md` — the previous
/// implementation stopped at HeapOwned / HeapShared / Borrow only,
/// missing Nullable wrappers around throwables).
fn type_name(program: &HirProgram, ty: &HirType) -> Option<String> {
    ty.peel_class_id().and_then(|id| class_name(program, id))
}

fn class_name(program: &HirProgram, id: TypeId) -> Option<String> {
    // O(1) `type_def` instead of linear `find`.
    if (id.0 as usize) >= program.types.len() {
        return None;
    }
    match program.type_def(id) {
        HirTypeDef::Class { name, .. }
        | HirTypeDef::Struct { name, .. }
        | HirTypeDef::Interface { name, .. }
        | HirTypeDef::Enum { name, .. }
        | HirTypeDef::Alias { name, .. } => Some(name.clone()),
    }
}

#[cfg(test)]
mod tests {
    use super::{is_checked, is_covered_chain};
    use std::collections::HashSet;

    fn names(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_string()).collect()
    }

    fn set(items: &[&str]) -> HashSet<String> {
        items.iter().map(|s| (*s).to_string()).collect()
    }

    /// A throw chain rooted in a checked family (`IOException`) is
    /// checked — the caller must catch it or declare `throws`.
    #[test]
    fn test_is_checked_io_exception_chain_is_checked() {
        assert!(is_checked(&names(&[
            "FileNotFoundException",
            "IOException"
        ])));
    }

    /// A throw chain in the unchecked family (`RuntimeException`
    /// descendant) is NOT checked — it propagates unannotated.
    #[test]
    fn test_is_checked_runtime_exception_chain_is_unchecked() {
        assert!(!is_checked(&names(&[
            "NullPointerException",
            "RuntimeException"
        ])));
    }

    /// An empty chain (non-class throw) is treated as unchecked — the
    /// E0005 coverage rule only governs the checked families.
    #[test]
    fn test_is_checked_empty_chain_is_unchecked() {
        assert!(!is_checked(&[]));
    }

    /// A checked throw covered by the enclosing function's `throws`
    /// set is covered — no E0005.
    #[test]
    fn test_is_covered_chain_own_throws_covers() {
        let chain = names(&["IOException"]);
        let own = set(&["IOException"]);
        assert!(is_covered_chain(&chain, &own, &[]));
    }

    /// A checked throw covered by an active `catch` frame is covered.
    #[test]
    fn test_is_covered_chain_catch_frame_covers() {
        let chain = names(&["IOException"]);
        let stack = vec![set(&["IOException"])];
        assert!(is_covered_chain(&chain, &HashSet::new(), &stack));
    }

    /// Catching a *parent* in the chain covers the thrown child — the
    /// coverage is polymorphic upward. `throw FileNotFoundException`
    /// is covered by `catch e : IOException`.
    #[test]
    fn test_is_covered_chain_parent_catch_covers_child() {
        let chain = names(&["FileNotFoundException", "IOException", "Exception"]);
        let stack = vec![set(&["Exception"])];
        assert!(is_covered_chain(&chain, &HashSet::new(), &stack));
    }

    /// Neither the `throws` set nor any catch frame names a class in
    /// the chain — the throw is uncovered, so E0005 would fire.
    #[test]
    fn test_is_covered_chain_no_handler_is_uncovered() {
        let chain = names(&["IOException", "Exception"]);
        let stack = vec![set(&["ParseException"])];
        assert!(!is_covered_chain(
            &chain,
            &set(&["SocketException"]),
            &stack
        ));
    }

    /// Catching the *child* does NOT cover a thrown parent — coverage
    /// is not polymorphic downward. A bare `Exception` chain is not
    /// covered by `catch e : IOException`.
    #[test]
    fn test_is_covered_chain_child_catch_does_not_cover_parent() {
        let chain = names(&["Exception"]);
        let stack = vec![set(&["IOException"])];
        assert!(!is_covered_chain(&chain, &HashSet::new(), &stack));
    }
}
