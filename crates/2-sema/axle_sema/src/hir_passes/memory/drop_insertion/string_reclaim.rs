//! A reassigned `string` accumulator releases the value each store supersedes.
//!
//! `s = s + x` mints a fresh buffer and displaces the one `s` held. A `string`
//! is off the release ledger, and the scope-exit free `ffi_string_ownership`
//! stamps is refused to any local written after its declaration, so nothing
//! else releases a displaced value: an accumulation loop would keep every
//! intermediate, one buffer per iteration.
//!
//! The local taken over is the one shape where every value it holds is
//! provably its own — the predicate `hir_analyses::memory::string_accumulator` states
//! once, for this pass and for `returns_owned_string`. Each store snapshots
//! the old pointer, runs, and frees the snapshot: the new value is computed
//! first, so `s = s + s` reads the old buffer before it goes. The final value
//! is released at scope exit like any owning binding, and a `return` of the
//! local skips it, as for any binding the exit value reads — the caller
//! releases it, `returns_owned_string` having counted the returned
//! accumulator as an owning producer. A literal is tagged static and its free
//! is a no-op, which is what lets the first store release the initial value
//! whatever it was.
//!
//! Entry: the author's body, before any cleanup is inserted. Exit: every
//! accumulator store is followed by the release of what it superseded, and
//! every accumulator declaration walked by the block rewrite is registered for
//! its scope-exit release.

use std::collections::HashSet;
use std::mem;

use axle_hir::{
    HirBlock, HirCallTarget, HirExpr, HirExprKind, HirFunction, HirStmt, HirStmtKind, HirType,
    LocalId, NodeBuilder,
};
use axle_hir_facts::ownership::retention::OwnershipFacts;
use axle_hir_facts::ownership::strings::OwnedStringProducers;

use super::collectors::collect_exit_escaping_locals;
use super::{collect_locals, Walker};
use crate::hir_analyses::memory::string_accumulator::{
    accumulator_locals, call_only_reads, StringCallees,
};

/// What the scan asks of a callee: how a call resolves, which callees hand
/// back a fresh buffer, and which have no body here.
#[derive(Clone, Copy)]
pub(super) struct CalleeFacts<'a> {
    /// Call-target resolution and per-parameter retention.
    pub(super) ownership: &'a OwnershipFacts,
    /// The callees proven to hand back a fresh owned `string`.
    pub(super) strings: &'a OwnedStringProducers,
    /// `FunctionId.0` of every function with no body in this compilation.
    pub(super) native_fns: &'a HashSet<u32>,
}

impl StringCallees for CalleeFacts<'_> {
    fn mints(&self, target: &HirCallTarget) -> bool {
        self.strings.call_returns_owned(target, self.ownership)
    }

    fn only_reads(&self, target: &HirCallTarget, index: usize) -> bool {
        call_only_reads(self.ownership, self.native_fns, target, index)
    }
}

/// The `string` locals of one function whose superseded values are released.
#[derive(Debug, Default)]
pub(super) struct StringAccumulators {
    ids: HashSet<LocalId>,
}

impl StringAccumulators {
    /// Scan `f` for them.
    pub(super) fn of(f: &HirFunction, callees: CalleeFacts<'_>) -> Self {
        Self {
            ids: accumulator_locals(f, &callees),
        }
    }

    /// `true` when `local` is taken over.
    pub(super) fn contains(&self, local: LocalId) -> bool {
        self.ids.contains(&local)
    }

    /// `true` when the function has none.
    pub(super) fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }

    /// The accumulator `expr` stores into, when it is a store of one.
    pub(super) fn store_target(&self, expr: &HirExpr) -> Option<LocalId> {
        let HirExprKind::Assign(assign) = &expr.kind else {
            return None;
        };
        assign
            .target
            .as_local()
            .filter(|local| self.contains(*local))
    }
}

impl Walker<'_> {
    /// Route one statement of a block, taking over the accumulator shapes and
    /// handing every other statement to [`Walker::handle_stmt`] unchanged.
    pub(super) fn handle_accumulator_stmt(&mut self, mut stmt: HirStmt, out: &mut Vec<HirStmt>) {
        if self.string_accumulators.is_empty() {
            self.handle_stmt(stmt, out);
            return;
        }
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            let local = decl.local;
            self.handle_stmt(stmt, out);
            self.after_declaration(local);
            return;
        }
        if let HirStmtKind::Expression(expr) = &stmt.kind {
            if let Some(local) = self.string_accumulators.store_target(expr) {
                self.release_superseded(local, stmt, out);
                return;
            }
        }
        self.bind_returned_copy(&mut stmt, out);
        self.handle_stmt(stmt, out);
    }

    /// Move a store parked in `block`'s result into its statements, where
    /// [`Self::handle_accumulator_stmt`] reaches it. The store is `Unit`, so
    /// the block yields the same value without it.
    pub(super) fn settle_accumulator_tail(&self, block: &mut HirBlock) {
        let parked = block
            .result
            .as_deref()
            .and_then(|result| self.string_accumulators.store_target(result));
        if parked.is_none() {
            return;
        }
        if let Some(result) = block.result.take() {
            let span = result.span;
            block
                .stmts
                .push(HirStmt::new(HirStmtKind::Expression(*result), span));
        }
    }

    /// An accumulator owes its final value at scope exit. Any other binding is
    /// told that no accumulator is storage it names: every read of one copies
    /// the bytes, so a value computed from it reaches none of them.
    fn after_declaration(&mut self, local: LocalId) {
        if self.string_accumulators.contains(local) {
            self.register_cleanup(local);
            return;
        }
        let accumulators = &self.string_accumulators;
        self.borrow_aliases
            .withdraw(local, |source| accumulators.contains(source));
    }

    /// `s = v;` → `let old = s; s = v; free(old);`.
    fn release_superseded(&mut self, local: LocalId, store: HirStmt, out: &mut Vec<HirStmt>) {
        let span = store.span;
        let held = self.build_expr(span, HirType::String, HirExprKind::Local(local));
        let (superseded, snapshot) = self.hoist_into_temp(held, span);
        out.push(snapshot);
        self.handle_stmt(store, out);
        let released = self.build_expr(span, HirType::String, HirExprKind::Local(superseded));
        out.push(HirStmt::new(HirStmtKind::StringFree(released), span));
    }

    /// Bind a returned value that copies out of an accumulator before the
    /// exit releases run, so the accumulator is released rather than kept
    /// alive for a value that does not name it.
    ///
    /// What the value may still name is carried onto the temp
    /// ([`super::borrow_alias`]), the accumulators excepted, so the exit keeps
    /// alive exactly what it would have kept for the expression itself.
    fn bind_returned_copy(&mut self, stmt: &mut HirStmt, out: &mut Vec<HirStmt>) {
        let span = stmt.span;
        let HirStmtKind::Return(Some(value)) = &mut stmt.kind else {
            return;
        };
        if value.ty.is_value_primitive() || matches!(value.kind, HirExprKind::Local(_)) {
            return;
        }
        let reads_accumulator = collect_locals(value)
            .into_iter()
            .any(|local| self.string_accumulators.contains(local));
        if !reads_accumulator {
            return;
        }
        let ty = value.ty.clone();
        let hole = self.build_expr(span, ty.clone(), HirExprKind::Error);
        let computed = mem::replace(value, hole);
        self.stamp_throwing_calls(&computed, span);
        let mut kept = collect_exit_escaping_locals(&computed, self.facts, self.strings);
        kept.retain(|local| !self.string_accumulators.contains(*local));
        let (tmp, decl) = self.hoist_into_temp(computed, span);
        self.borrow_aliases.record(tmp, kept);
        *value = self.build_expr(span, ty, HirExprKind::Local(tmp));
        out.push(decl);
    }
}

#[cfg(test)]
mod tests {
    use axle_hir::visitor::{walk_hir_stmt, HirVisit};
    use axle_hir::{HirFunction, HirProgram, HirStmt, HirStmtKind};

    use crate::tests;

    /// The number of `StringFree` statements in `f`'s body, nested blocks
    /// included.
    fn string_frees(f: &HirFunction) -> usize {
        #[derive(Default)]
        struct Count {
            frees: usize,
        }
        impl HirVisit for Count {
            fn visit_stmt(&mut self, stmt: &HirStmt) {
                if matches!(stmt.kind, HirStmtKind::StringFree(_)) {
                    self.frees += 1;
                }
                walk_hir_stmt(self, stmt);
            }
        }
        let mut count = Count::default();
        count.visit_block(&f.body);
        count.frees
    }

    fn function<'p>(program: &'p HirProgram, name: &str) -> &'p HirFunction {
        program
            .functions
            .iter()
            .find(|f| f.name == name)
            .expect("the fixture declares the function")
    }

    /// `s = s + "y"` in a loop releases what each store displaced. Without the
    /// release nothing in the pipeline frees a reassigned `string` at all, so
    /// the body carries no `StringFree` and every iteration leaks a buffer.
    #[test]
    fn test_string_accumulator_store_releases_the_superseded_value() {
        let program = tests::analyze_code_uninlined(
            "fn grow(n : i32) : string {
    let mut s : string = \"x\";
    for (i of 0..n) { s = s + \"y\"; }
    return s;
}
fn main() : i32 {
    let mut t : string = grow(3);
    return t.length - 4;
}
",
        );
        assert!(
            string_frees(function(&program, "grow")) >= 1,
            "the store must release the value it supersedes"
        );
    }

    /// A second name on the buffer (`let t = s`) is a read that does not
    /// copy: `t` would still hold the value a store releases, so `s` is left
    /// alone — the leak it had, not a use-after-free.
    #[test]
    fn test_string_accumulator_aliased_by_a_binding_is_not_taken_over() {
        let program = tests::analyze_code_uninlined(
            "fn keep(n : i32) : string {
    let mut s : string = \"x\";
    let mut t : string = s;
    for (i of 0..n) { s = s + \"y\"; }
    return t;
}
fn main() : i32 {
    let r : string = keep(3);
    return r.length - 1;
}
",
        );
        assert_eq!(
            string_frees(function(&program, "keep")),
            0,
            "an accumulator another binding names must not be released"
        );
    }
}
