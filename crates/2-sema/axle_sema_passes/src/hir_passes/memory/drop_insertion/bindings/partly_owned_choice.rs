//! A choice that yields a value of this body's on one branch and somebody
//! else's on another: the branch that ran says which it was.
//!
//! ```text
//! let x = c ? lent : make();
//!
//! let foreign = false;
//! let x = c ? { foreign = true; lent } : { foreign = false; make() };
//! let moved = foreign;                      // the drop flag of `x`
//! if (!moved) { release(x); }               // at every exit
//! ```
//!
//! No single release is right for both branches, so the name is a drop-flag
//! candidate (`bindings::flag_candidates`) and its flag starts as the branch
//! left it. A store does the same after it has released the value it displaces,
//! which still answers to the flag as it stood: that is why the branches write
//! a local of their own rather than the flag.
//!
//! Both sides are marked, not the foreign one alone: `lent ?? make()` evaluates
//! its first side even when it takes the second.
//!
//! Entry: a declaration or a store of a planned candidate, its nested blocks
//! already walked. Exit: the branches marked, and the local they write waiting
//! in `foreign_choice` for whoever settles the flag.

use axle_diagnostics::Span;
use axle_hir_core::ids::LocalId;

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};
use axle_hir::stmt::{HirStmt, HirStmtKind};

use super::drop_flags::FlagState;
use super::fresh_storage::FreshStorage;
use crate::hir_passes::memory::drop_insertion::walk::walker::Walker;

impl Walker<'_> {
    /// Mark the branches of the choice `stmt` binds to a flag candidate.
    pub(in super::super) fn mark_foreign_branches(
        &mut self,
        stmt: &mut HirStmt,
        out: &mut Vec<HirStmt>,
    ) {
        if let HirStmtKind::VariableDecl(decl) = &mut stmt.kind {
            let local = decl.local;
            if let Some(init) = &mut decl.init {
                self.mark_branches_of(local, init, out);
            }
        }
        if let HirStmtKind::Expression(expr) = &mut stmt.kind {
            self.mark_foreign_branches_of_store(expr, out);
        }
    }

    /// [`Self::mark_foreign_branches`] for a store, a statement or a block's
    /// tail.
    pub(in super::super) fn mark_foreign_branches_of_store(
        &mut self,
        store: &mut HirExpr,
        out: &mut Vec<HirStmt>,
    ) {
        let HirExprKind::Assign(assign) = &mut store.kind else {
            return;
        };
        if let HirLValue::Local(local) = assign.target {
            self.mark_branches_of(local, &mut assign.value, out);
        }
    }

    fn mark_branches_of(&mut self, local: LocalId, value: &mut HirExpr, out: &mut Vec<HirStmt>) {
        let picks_an_owner = self.drop_flags.is_candidate(local)
            && FreshStorage::of(value, self.callee_returns()).is_partly_owned();
        if !picks_an_owner {
            return;
        }
        let foreign = self.declare_foreign_branch(local, value.span, out);
        value.withdraw_branchless_coalesce();
        value.for_each_value_leaf_mut(&mut |leaf| self.mark_branch(foreign, leaf));
        self.foreign_choice = Some(foreign);
    }

    /// `{ foreign = <state>; leaf }`. A branch that jumps away yields nothing
    /// to state the owner of.
    fn mark_branch(&mut self, foreign: LocalId, leaf: &mut HirExpr) {
        if leaf.leaves_join() {
            return;
        }
        let owned = FreshStorage::of(leaf.peel_casts(), self.callee_returns());
        let state = match owned.is_released_by_the_binding() {
            true => FlagState::Clear,
            false => FlagState::Set,
        };
        let mark = self.flag_assignment(foreign, state, leaf.span);
        // The leaf is cloned so the marked form can be built around it in place.
        *leaf = self.preceded_by(mark, leaf.clone());
    }

    /// `flag = foreign;` for the choice just marked, when there was one: the
    /// flag starts as the branch that ran left it.
    pub(in super::super) fn flag_follows_the_branch(
        &mut self,
        flag: LocalId,
        span: Span,
    ) -> Option<HirStmt> {
        let foreign = self.foreign_choice.take()?;
        Some(self.flag_copy(flag, foreign, span))
    }
}

#[cfg(test)]
mod tests {
    use axle_hir_core::naming;

    use crate::hir_passes::memory::drop_insertion::test_support::flagged_names;
    use crate::tests;
    use crate::tests::user_fn;

    const PRELUDE: &str =
        "class Node { pub v : i32; constructor(v : i32) { self.v = v; } drop() {} }
fn make(v : i32) : Node { return new Node(v); }
fn arr(v : i32) : i32[] { return [v, 5]; }
";

    /// The flagged names of a `scenario` with `body`, and how many choices it
    /// asks who owns what they yield.
    fn flags_of(body: &str) -> (Vec<String>, usize) {
        let source = format!(
            "{PRELUDE}fn scenario(c : bool, k : i32, p : Node, q : i32[]) : i32 {{ {body} }}
"
        );
        let program = tests::analyze_code_uninlined(&source);
        let f = user_fn(&program, "scenario");
        let marked = f
            .locals
            .iter()
            .filter(|local| {
                f.locals
                    .iter()
                    .any(|named| local.name == naming::foreign_branch_temp(named.id))
            })
            .count();
        (flagged_names(f), marked)
    }

    #[test]
    fn test_partly_owned_choice_the_branch_sets_the_flag_of_the_name() {
        for body in [
            "let x = c ? p : make(1); return x.v;",
            "let x = c ? make(1) : p; return x.v;",
            "let x = c ? q : arr(1); return x[0];",
            "let x = match k { 1 => p, 2 => make(2), _ => make(3) }; return x.v;",
            "let x = c ? (k > 1 ? p : make(1)) : make(2); return x.v;",
            "var x = make(0); x = c ? p : make(1); return x.v;",
            "var x = make(0); if (k > 1) { x = c ? p : make(1); } return x.v;",
        ] {
            assert_eq!(flags_of(body), (vec!["x".to_string()], 1), "{body}");
        }
    }

    #[test]
    fn test_partly_owned_choice_one_owner_on_every_branch_marks_nothing() {
        for body in [
            "let x = c ? make(1) : make(2); return x.v;",
            "let x = c ? p : p; return x.v;",
            "let x = c ? 1 : 2; return x;",
            "var x = make(0); x = c ? make(1) : make(2); return x.v;",
        ] {
            assert_eq!(flags_of(body), (Vec::new(), 0), "{body}");
        }
    }
}
