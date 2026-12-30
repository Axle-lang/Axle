//! The bindings that start at null and are given their value by a store.
//!
//! `var t : T | null = null; … t = make();` owns what the store gives it as
//! surely as `var t = make();` does. Read at the declaration alone it owns
//! nothing, and no later statement is a declaration, so the release is filed
//! where the null is written: a null releases nothing, and every path that
//! exits before the store is served by the same release as one that exits
//! after it.
//!
//! ```text
//! var t : T | null = null;     // the release of t is filed here
//! if (c) { t = make(); }       // what it frees, on this path
//! …                            // exit: release(t), a no-op on the other path
//! ```
//!
//! From there the binding is any other owner: a store that lends it a value, a
//! move, a second name are answered by the ledger and the drop flags.
//!
//! Entry: the body, untouched. Exit: the bindings declared at null, or with no
//! value at all, that some store makes the sole owner of what they hold. One
//! that only ever borrows is left out, so it files nothing.

use std::collections::HashSet;

use axle_hir_core::ids::LocalId;

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};
use axle_hir::program::HirFunction;
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirVariableDecl};
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};

use super::reclaimable_ty::ReclaimableTypes;
use crate::hir_passes::memory::drop_insertion::program::callee_returns::CalleeReturns;

/// The bindings of one body that own what a store gives them after the null
/// they start at.
#[derive(Clone, Debug, Default)]
pub(in super::super) struct NullStarts {
    owners: HashSet<LocalId>,
}

impl NullStarts {
    /// The null starts of `f` whose type a release of the local frees outright.
    pub(in super::super) fn of(
        f: &HirFunction,
        results: CalleeReturns<'_>,
        types: ReclaimableTypes<'_>,
    ) -> Self {
        let mut found = Finder {
            results,
            types,
            declared: HashSet::new(),
            filled: HashSet::new(),
        };
        found.visit_block(&f.body);
        let Finder {
            mut declared,
            filled,
            ..
        } = found;
        declared.retain(|local| filled.contains(local));
        Self { owners: declared }
    }

    /// `true` when `local` starts at null and owns what a store gives it.
    pub(in super::super) fn contains(&self, local: LocalId) -> bool {
        self.owners.contains(&local)
    }
}

struct Finder<'a> {
    results: CalleeReturns<'a>,
    types: ReclaimableTypes<'a>,
    /// The bindings declared at null, or with no value.
    declared: HashSet<LocalId>,
    /// The locals some store makes the sole owner of its value.
    filled: HashSet<LocalId>,
}

impl Finder<'_> {
    fn starts_at_null(&self, decl: &HirVariableDecl) -> bool {
        let holds_nothing = decl
            .init
            .as_ref()
            .is_none_or(|init| matches!(init.peel_casts().kind, HirExprKind::NullLiteral));
        holds_nothing && self.types.admits_null(&decl.ty)
    }

    /// The name the last statement of `block` gives an object the block made:
    /// `{ let made = new T(); …; t = made; }`. The name that held it ends with the block,
    /// so `t` is its one owner, as if the object had been made in the store.
    fn name_given_at_the_end_of(&self, block: &HirBlock) -> Option<LocalId> {
        let last = match block.result.as_deref() {
            Some(result) => result,
            None => block.stmts.last()?.as_expression()?,
        };
        let HirExprKind::Assign(store) = &last.kind else {
            return None;
        };
        let target = store.target.as_local()?;
        let given = store.value.reads_local_under_casts()?;
        self.made_by(block, given).then_some(target)
    }

    /// Whether `name` holds an object a statement of `block` made, straight or through
    /// other names the block declares.
    fn made_by(&self, block: &HirBlock, name: LocalId) -> bool {
        let mut held = name;
        let last_first = block.stmts.iter().rev();
        let declarations = last_first.filter_map(HirStmt::as_variable_decl);
        for decl in declarations {
            if decl.local != held {
                continue;
            }
            let Some(init) = &decl.init else {
                return false;
            };
            match init.reads_local_under_casts() {
                Some(source) => held = source,
                None => return self.results.makes_a_sole_owner(init),
            }
        }
        false
    }
}

impl HirVisit for Finder<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            if self.starts_at_null(decl) {
                self.declared.insert(decl.local);
            }
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_block(&mut self, block: &HirBlock) {
        self.filled.extend(self.name_given_at_the_end_of(block));
        walk_hir_block(self, block);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Assign(assign) = &expr.kind {
            if let HirLValue::Local(target) = &assign.target {
                if self.results.makes_a_sole_owner(&assign.value) {
                    self.filled.insert(*target);
                }
            }
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use crate::hir_passes::memory::drop_insertion::test_support::with_program_tables;
    use crate::tests;

    use super::*;

    /// The class and the makers every body below draws from. Each maker loops, so
    /// no inliner turns the call into the allocation behind it.
    const MAKERS: &str = "trait Shape { fn area(self) : i64; }
class Node : Shape {
    pub n : i64;
    Node(n : i64) { self.n = n; }
    fn area(self) : i64 { return self.n; }
}
struct Pair { a : i64; b : i64; }
fn make(n : i64) : Node { var k : i64 = 0; while (k < n) { k = k + 1; } return new Node(k); }
fn row(n : i64) : i64[] { var xs : i64[] = new i64[n]; xs[0] = n; return xs; }
fn keep(own node : Node) : void {}
";

    /// The names of the locals of `caller` that start at null and own a store.
    fn null_starts(caller: &str) -> Vec<String> {
        let program = tests::analyze_code_uninlined(&format!("{MAKERS}{caller}"));
        let f = tests::user_fn(&program, "caller");
        let starts = with_program_tables(&program, |tables| {
            NullStarts::of(f, tables.callee_returns(), tables.reclaimable_types())
        });
        f.locals
            .iter()
            .filter(|local| starts.contains(local.id))
            .map(|local| local.name.clone())
            .collect()
    }

    #[test]
    fn test_null_start_given_a_made_object_in_a_branch_owns_it() {
        let found = null_starts(
            "fn caller(n : i64) : i64 {
    var t : Node | null = null;
    if (n > 0) { t = make(n); }
    if (t != null) { return t.n; }
    return 0;
}
",
        );
        assert_eq!(found, ["t"]);
    }

    #[test]
    fn test_null_start_declared_without_a_value_owns_what_a_branch_stores() {
        let found = null_starts(
            "fn caller(n : i64) : i64 {
    var xs : i64[];
    if (n > 0) { xs = row(n); } else { xs = row(1); }
    return xs[0];
}
",
        );
        assert_eq!(found, ["xs"]);
    }

    /// A value received under its trait is the same object.
    #[test]
    fn test_null_start_given_an_object_under_its_trait_owns_it() {
        let found = null_starts(
            "fn caller(n : i64) : i64 {
    var t : Shape | null = null;
    if (n > 0) { t = make(n); }
    if (t != null) { return t.area(); }
    return 0;
}
",
        );
        assert_eq!(found, ["t"]);
    }

    /// Nothing the body stores is its own, so there is no release to file.
    #[test]
    fn test_null_start_given_only_a_parameter_owns_nothing() {
        let found = null_starts(
            "fn caller(n : i64, theirs : Node) : i64 {
    var t : Node | null = null;
    if (n > 0) { t = theirs; }
    if (t != null) { return t.n; }
    return 0;
}
",
        );
        assert!(found.is_empty(), "{found:?}");
    }

    /// One owned store is enough: the borrowed one is the drop flag's business.
    #[test]
    fn test_null_start_given_a_parameter_on_one_path_still_owns_the_other() {
        let found = null_starts(
            "fn caller(n : i64, theirs : Node) : i64 {
    var t : Node | null = null;
    if (n > 0) { t = make(n); } else { t = theirs; }
    if (t != null) { return t.n; }
    return 0;
}
",
        );
        assert_eq!(found, ["t"]);
    }

    /// A move does not change who owns the value until it leaves.
    #[test]
    fn test_null_start_given_away_later_is_still_a_null_start() {
        let found = null_starts(
            "fn caller(n : i64) : i64 {
    var t : Node | null = null;
    if (n > 0) { t = make(n); }
    if (t != null) { keep(own t); }
    return n;
}
",
        );
        assert_eq!(found, ["t"]);
    }

    #[test]
    fn test_null_start_a_binding_with_a_first_value_is_not_one() {
        let found = null_starts(
            "fn caller(n : i64) : i64 {
    var t : Node = make(n);
    if (n > 0) { t = make(1); }
    return t.n;
}
",
        );
        assert!(found.is_empty(), "{found:?}");
    }

    /// The null of an inline struct is a tag beside its bytes, no pointer a
    /// release could skip.
    #[test]
    fn test_null_start_an_inline_struct_is_not_one() {
        let found = null_starts(
            "fn caller(n : i64) : i64 {
    var p : Pair | null = null;
    if (n > 0) { p = Pair { a: n, b: n }; }
    if (p != null) { return p.a; }
    return 0;
}
",
        );
        assert!(found.is_empty(), "{found:?}");
    }

    /// The object has a name of its own until the block that made it ends.
    #[test]
    fn test_null_start_a_name_given_at_the_end_of_a_block_owns_what_it_is_given() {
        let blocks = [
            "let made = make(n); t = made;",
            "let made = make(n); let again = made; t = again;",
        ];
        for block in blocks {
            let found = null_starts(&format!(
                "fn caller(n : i64) : i64 {{
    var t : Node | null = null;
    if (n > 0) {{ {block} }}
    if (t != null) {{ return t.n; }}
    return 0;
}}
"
            ));
            assert_eq!(found, ["t"], "{block}");
        }
    }

    /// The first name outlives the block, or never owned the object.
    #[test]
    fn test_null_start_a_name_lent_at_the_end_of_a_block_is_not_one() {
        let bodies = [
            "let made = make(n); if (n > 0) { t = made; }",
            "if (n > 0) { let seen = given; t = seen; }",
            "if (n > 0) { let seen = given; let again = seen; t = again; }",
        ];
        for body in bodies {
            let found = null_starts(&format!(
                "fn caller(given : Node, n : i64) : i64 {{
    var t : Node | null = null;
    {body}
    if (t != null) {{ return t.n; }}
    return 0;
}}
"
            ));
            assert!(found.is_empty(), "{body}: {found:?}");
        }
    }

    /// A store inside a loop and one inside a `try` are stores like any other.
    #[test]
    fn test_null_start_is_found_under_a_loop_and_a_try() {
        let found = null_starts(
            "fn caller(n : i64) : i64 {
    var last : Node | null = null;
    var caught : Node | null = null;
    for i of 0..3 { last = make(n + i); }
    try { caught = make(n); } catch e : Exception { caught = null; }
    if (last != null) { return last.n; }
    return 0;
}
",
        );
        assert_eq!(found, ["last", "caught"]);
    }
}
