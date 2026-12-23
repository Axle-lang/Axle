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
//! once, for this pass and for `returns_owned_string`. What a store displaces
//! is released where every local store is decided,
//! `Walker::reclaim_reassigned_local`, which reads this set as its proof of
//! sole ownership and files the store's verdict. The final value is filed
//! through the release door as this body's acquisition and released at scope
//! exit like any owning binding, and a `return` of the
//! local skips it, as for any binding the exit value reads — the caller
//! releases it, `returns_owned_string` having counted the returned
//! accumulator as an owning producer. A literal is tagged static and its free
//! is a no-op, which is what lets the first store release the initial value
//! whatever it was.
//!
//! A `string | null` local is taken over by the same predicate, with `null` as
//! its own value: the snapshot and its release keep the local's nullable type,
//! and the string door skips a null, so the store that displaces the initial
//! `null` releases nothing.
//!
//! Entry: the author's body, before any cleanup is inserted. Exit: every
//! accumulator declaration walked by the block rewrite is registered for its
//! scope-exit release, and a returned copy out of one is bound ahead of the
//! exit releases.

use std::collections::HashSet;
use std::mem;

use axle_hir_core::ids::LocalId;

use axle_hir::build::NodeBuilder;
use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::HirFunction;
use axle_hir::stmt::{HirStmt, HirStmtKind};

use axle_sema_facts::ownership::retention::OwnershipFacts;
use axle_sema_facts::ownership::strings::OwnedStringProducers;

use crate::hir_analyses::memory::string_accumulator::{
    accumulator_locals, call_only_reads, StringCallees,
};
use crate::hir_passes::memory::drop_insertion::ledger::release::ReleasePlan;
use crate::hir_passes::memory::drop_insertion::program::collectors::collect_locals;
use crate::hir_passes::memory::drop_insertion::walk::walker::Walker;

/// What the scan asks of a callee: how a call resolves, which callees hand
/// back a fresh buffer, and which have no body here.
#[derive(Clone, Copy)]
pub(in super::super) struct CalleeFacts<'a> {
    /// Call-target resolution and per-parameter retention.
    pub(in super::super) ownership: &'a OwnershipFacts,
    /// The callees proven to hand back a fresh owned `string`.
    pub(in super::super) strings: &'a OwnedStringProducers,
    /// `FunctionId.0` of every function with no body in this compilation.
    pub(in super::super) native_fns: &'a HashSet<u32>,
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
pub(in super::super) struct StringAccumulators {
    ids: HashSet<LocalId>,
}

impl StringAccumulators {
    /// Scan `f` for them.
    pub(in super::super) fn of(f: &HirFunction, callees: CalleeFacts<'_>) -> Self {
        Self {
            ids: accumulator_locals(f, &callees),
        }
    }

    /// A set naming `locals`, for a fixture that seeds the walker by hand.
    #[cfg(test)]
    pub(in super::super) fn of_locals(locals: impl IntoIterator<Item = LocalId>) -> Self {
        Self {
            ids: locals.into_iter().collect(),
        }
    }

    /// `true` when `local` is taken over.
    pub(in super::super) fn contains(&self, local: LocalId) -> bool {
        self.ids.contains(&local)
    }

    /// `true` when the function has none.
    pub(super) fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }

    /// The accumulator `expr` stores into, when it is a store of one.
    pub(in super::super) fn store_target(&self, expr: &HirExpr) -> Option<LocalId> {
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
    /// handing every other statement to `Walker::handle_stmt` unchanged.
    pub(in super::super) fn handle_accumulator_stmt(
        &mut self,
        mut stmt: HirStmt,
        out: &mut Vec<HirStmt>,
    ) {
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
        self.bind_returned_copy(&mut stmt, out);
        self.handle_stmt(stmt, out);
    }

    /// An accumulator owes its final value at scope exit. Any other binding is
    /// told that no accumulator is storage it names: every read of one copies
    /// the bytes, so a value computed from it reaches none of them.
    fn after_declaration(&mut self, local: LocalId) {
        if self.string_accumulators.contains(local) {
            // Every value the accumulator holds is its own, the predicate's
            // proof, so its final one is this body's acquisition.
            self.file_release_acquired(local, ReleasePlan::ByType);
            return;
        }
        let accumulators = &self.string_accumulators;
        self.borrow_aliases
            .withdraw(&local, |source| accumulators.contains(*source));
    }

    /// Bind a returned value that copies out of an accumulator before the
    /// exit releases run, so the accumulator is released rather than kept
    /// alive for a value that does not name it.
    ///
    /// What the value may still name is carried onto the temp
    /// (`bindings::borrow_alias`), the accumulators excepted, so the exit keeps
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
        let mut kept = self.tables.exit_retention.locals_kept_by(&computed);
        kept.retain(|local| !self.string_accumulators.contains(*local));
        let (tmp, decl) = self.hoist_into_temp(computed, span);
        self.borrow_aliases.record(tmp, kept);
        *value = self.build_expr(span, ty, HirExprKind::Local(tmp));
        out.push(decl);
    }
}

#[cfg(test)]
mod tests {
    use axle_hir_core::naming;

    use axle_hir::program::{HirFunction, HirProgram};
    use axle_hir::stmt::{HirStmt, HirStmtKind};
    use axle_hir::visitor::{walk_hir_stmt, HirVisit};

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
    var s : string = \"x\";
    for (i of 0..n) { s = s + \"y\"; }
    return s;
}
fn main() : i32 {
    var t : string = grow(3);
    return t.length - 4;
}
",
        );
        assert!(
            string_frees(function(&program, "grow")) >= 1,
            "the store must release the value it supersedes"
        );
    }

    const MINE_PRELUDE: &str = "exception Mine {
    pub(file) message : string;
    constructor(m : string) { self.message = m; }
}
fn throwBuilt(i : i64) : void ! Mine {
    throw Mine(\"bad \" + i.toString());
}
";

    /// A `string | null` declared outside a `try` and assigned the handler's
    /// message owns the copy the handler makes: the store releases what it
    /// displaces, and every exit releases the final value. Without it the copy
    /// has no release at all.
    #[test]
    fn test_string_accumulator_nullable_kept_from_a_handler_is_released() {
        let program = tests::analyze_code_uninlined(&format!(
            "{MINE_PRELUDE}fn main() : i32 {{
    var kept : string | null = null;
    try {{ throwBuilt(1); }} catch e : Mine {{ kept = e.message; }}
    if (kept == null) {{ return 1; }}
    return 0;
}}
"
        ));
        assert!(
            string_frees(function(&program, "main")) >= 2,
            "the nullable must release the value its store displaces and its final value"
        );
    }

    /// A nullable read through `??` yields a view of the buffer, so the local
    /// is not taken over — the leak it had, never a release of storage the view
    /// still names.
    #[test]
    fn test_string_accumulator_nullable_read_through_coalesce_is_not_taken_over() {
        let program = tests::analyze_code_uninlined(&format!(
            "{MINE_PRELUDE}fn main() : i32 {{
    var kept : string | null = null;
    try {{ throwBuilt(1); }} catch e : Mine {{ kept = e.message; }}
    let got : string = kept ?? \"\";
    return got.length - 5;
}}
"
        ));
        assert_eq!(
            string_frees(function(&program, "main")),
            0,
            "a nullable whose value is viewed through `??` must not be released"
        );
    }

    /// A second name on the buffer (`let t = s`) is a read that does not
    /// copy: `t` would still hold the value a store releases, so `s` is left
    /// alone — the leak it had, not a use-after-free.
    #[test]
    fn test_string_accumulator_aliased_by_a_binding_is_not_taken_over() {
        let program = tests::analyze_code_uninlined(
            "fn keep(n : i32) : string {
    var s : string = \"x\";
    var t : string = s;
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

    /// The string releases of the machine of `probe`, written as `body`, and
    /// those of `probe` called directly.
    fn frees_of_both_forms(body: &str) -> (usize, usize) {
        let source = format!(
            "exception Boom {{}}
fn part(seed : string, n : i32) : string ! Boom {{
    sleep(1);
    if (n == 2) {{ throw Boom(); }}
    return seed + \"x\";
}}
fn probe(seed : string, n : i32) : string {{ {body} }}
fn main() : i32 {{
    let direct : string = probe(\"a\", 1);
    let launched : string = await spawn probe(\"a\", 1);
    return direct.length - launched.length;
}}
"
        );
        let program = tests::analyze_code(&source).expect("the fixture compiles");
        let machine = naming::machine_clone_name("probe");
        (
            string_frees(tests::user_fn(&program, &machine)),
            string_frees(tests::user_fn(&program, "probe")),
        )
    }

    /// A frame holds the accumulator across its waits, and each store still
    /// releases what it displaces.
    #[test]
    fn test_string_accumulator_of_a_machine_releases_the_superseded_value() {
        for body in [
            "var s : string = seed + \"y\"; for (i of 0..n) { sleep(1); s = s + \"z\"; } return s;",
            "var s : string = \"\"; for (i of 0..n) { try { s = part(seed, i); } catch e : Boom { } } return s;",
            "var s : string = \"\"; try { s = part(seed, 1); s = part(seed, 2); } catch e : Boom { s = \"no\"; } return s;",
            "var s : string = \"\"; if (n > 0) { sleep(1); s = s + seed; } return s + \"!\";",
        ] {
            let (machine, direct) = frees_of_both_forms(body);
            assert!(machine >= 1, "nothing releases the old value: {body}");
            assert_eq!(machine, direct, "the two forms disagree: {body}");
        }
    }

    /// The refusals hold in a machine as they do elsewhere.
    #[test]
    fn test_string_accumulator_of_a_machine_another_name_reads_is_left_alone() {
        let (machine, _) = frees_of_both_forms(
            "var s : string = \"x\"; var t : string = s;
             for (i of 0..n) { sleep(1); s = s + \"y\"; }
             return t;",
        );
        assert_eq!(machine, 0);
    }

    /// `return part(…)` waits for the text and hands it on, so whoever awaits
    /// the machine releases it as a direct caller would.
    #[test]
    fn test_string_of_a_machine_that_returns_an_awaited_call_is_its_awaiters() {
        let source = "fn part(n : i32) : string { sleep(1); return n.toString(); }
fn relay(n : i32) : string { return part(n); }
fn main() : i32 { return (await spawn relay(1)).length - relay(1).length; }
";
        let program = tests::analyze_code(source).expect("the fixture compiles");
        for name in ["relay".to_string(), naming::machine_clone_name("relay")] {
            assert!(
                tests::user_fn(&program, &name).returns_owned_string,
                "{name} hands a fresh string over"
            );
        }
    }
}
