//! The locals a drop flag can serve, read off the untouched body.
//!
//! A flag records at run time that a local was handed to a callee, so the
//! scope-exit release of the local can run on the paths that did not hand it on.
//! That only holds for a local whose every departure and every store the walk
//! can see, so the answer is a conjunction of facts about the whole body:
//!
//! * the name leaves **only** as an argument of a call on a statement's spine
//!   (`MovedLocals::rebindable`), so the walk sees each departure;
//! * the binding is a `let` in a block, whose initialiser is a fresh allocation
//!   the body made — the storage the flagged release will free;
//! * some departure sits in a different block than the declaration, so the move
//!   is conditional. A move on every path of the declaring block needs no flag:
//!   `bindings::hand_release` answers it;
//! * every store into the name is a statement of its own or a block's tail,
//!   where the walk can order the release of the displaced value around it, and
//!   no store or declaration copies the value of another name into it or out of
//!   it, so no second name reaches the storage the flag stands for;
//! * no statement both moves the name and stores into it.
//!
//! Entry: the body as the author wrote it, with the call-move reading and the
//! rebindable set the move collector produced. Exit: the locals that satisfy the
//! conjunction; the walk decides at the declaration whether it can keep the
//! promise.

use std::collections::{HashMap, HashSet};

use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{
    HirBlock, HirExpr, HirExprKind, HirForLoopStmt, HirLValue, HirStmt, HirStmtKind,
    HirVariableDecl, LocalId,
};

use super::call_moves::CallMoves;

/// The locals of `rebindable` a drop flag can serve in `body`.
pub(in super::super) fn flag_candidates(
    body: &HirBlock,
    calls: CallMoves<'_>,
    rebindable: &HashSet<LocalId>,
) -> HashSet<LocalId> {
    let mut scan = Scan {
        calls,
        depth: 0,
        declared_at: HashMap::new(),
        allocated: HashSet::new(),
        loop_inits: HashSet::new(),
        conditional: HashSet::new(),
        entangled: HashSet::new(),
        stores: HashMap::new(),
        statement_stores: HashMap::new(),
    };
    scan.visit_block(body);
    scan.verdict(rebindable)
}

/// What one walk over the body gathers, per local.
struct Scan<'a> {
    calls: CallMoves<'a>,
    /// How many blocks deep the visit is; the body is the first.
    depth: usize,
    /// The block depth each `let` was written at.
    declared_at: HashMap<LocalId, usize>,
    /// The locals whose initialiser is a bare heap allocation.
    allocated: HashSet<LocalId>,
    /// The locals a `for` header declares: their declaration is not a statement
    /// of a block, so nothing can follow it there.
    loop_inits: HashSet<LocalId>,
    /// The locals a call on a statement's spine moves from a block other than
    /// the one that declared them.
    conditional: HashSet<LocalId>,
    /// The locals copied into or out of another name, or moved by the statement
    /// that also stores into them.
    entangled: HashSet<LocalId>,
    /// Every store into a local, wherever it sits.
    stores: HashMap<LocalId, usize>,
    /// The stores that are a statement, or a block's tail, by themselves.
    statement_stores: HashMap<LocalId, usize>,
}

impl Scan<'_> {
    /// The candidates among `rebindable`.
    fn verdict(self, rebindable: &HashSet<LocalId>) -> HashSet<LocalId> {
        rebindable
            .iter()
            .copied()
            .filter(|local| {
                self.declared_at.contains_key(local)
                    && self.allocated.contains(local)
                    && self.conditional.contains(local)
                    && !self.loop_inits.contains(local)
                    && !self.entangled.contains(local)
                    && self.stores.get(local) == self.statement_stores.get(local)
            })
            .collect()
    }

    fn note_declaration(&mut self, decl: &HirVariableDecl) {
        self.declared_at.insert(decl.local, self.depth);
        let Some(init) = &decl.init else {
            return;
        };
        if matches!(
            init.kind,
            HirExprKind::HeapAlloc(_) | HirExprKind::NewArray(_)
        ) {
            self.allocated.insert(decl.local);
        }
        if let Some(source) = init.peel_to_local() {
            self.entangled.insert(source);
            self.entangled.insert(decl.local);
        }
    }

    fn note_loop_header(&mut self, header: &HirForLoopStmt) {
        let Some(init) = header.init.as_deref() else {
            return;
        };
        if let HirStmtKind::VariableDecl(decl) = &init.kind {
            self.loop_inits.insert(decl.local);
        }
    }

    /// A statement, or a block's tail: the shapes the walk reads in place.
    fn note_statement(&mut self, expr: &HirExpr) {
        let moved = self.calls.spine_moves(expr);
        for local in &moved {
            if self.declared_at.get(local) != Some(&self.depth) {
                self.conditional.insert(*local);
            }
        }
        let HirExprKind::Assign(assign) = &expr.kind else {
            return;
        };
        let HirLValue::Local(target) = &assign.target else {
            return;
        };
        *self.statement_stores.entry(*target).or_default() += 1;
        if moved.contains(target) {
            self.entangled.insert(*target);
        }
    }
}

impl HirVisit for Scan<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            self.note_declaration(decl);
        }
        if let HirStmtKind::ForLoop(header) = &stmt.kind {
            self.note_loop_header(header);
        }
        if let HirStmtKind::Expression(expr) = &stmt.kind {
            self.note_statement(expr);
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_block(&mut self, block: &HirBlock) {
        self.depth += 1;
        if let Some(result) = &block.result {
            self.note_statement(result);
        }
        walk_hir_block(self, block);
        self.depth -= 1;
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Assign(assign) = &expr.kind {
            if let HirLValue::Local(target) = &assign.target {
                *self.stores.entry(*target).or_default() += 1;
                if let Some(source) = assign.value.peel_to_local() {
                    self.entangled.insert(*target);
                    self.entangled.insert(source);
                }
            }
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use axle_hir_facts::ownership::retention::OwnershipFacts;

    use super::*;
    use crate::hir_analyses::memory::launch_result::{CalleeVerdicts, ResultProofs};
    use crate::hir_passes::memory::drop_insertion::bindings::moved_out::{
        collect_moved_out, TeardownFacts,
    };
    use crate::tests;
    use axle_hir::TypeIndices;
    use axle_hir_facts::ownership::strings::OwnedStringProducers;

    /// The callee every case hands its argument to.
    const SINK: &str = "fn sink(own xs : i64[]) : void {}
";

    /// The names of the locals of `caller` the scan accepts.
    fn candidate_names(source: &str) -> Vec<String> {
        let program = tests::analyze_code_uninlined(source);
        let facts = OwnershipFacts::build(&program);
        let f = program
            .functions
            .iter()
            .find(|f| f.name == "caller")
            .expect("the fixture declares `caller`");
        let destructors: HashSet<_> = TypeIndices::compute(&program)
            .destructors
            .keys()
            .copied()
            .collect();
        let rebound_locals = axle_hir::collect_binding_writes(&f.body).locals;
        let strings = OwnedStringProducers::build(&program);
        let callees = CalleeVerdicts::new(&program, HashSet::new());
        let calls = CallMoves {
            facts: &facts,
            results: ResultProofs {
                ownership: &facts,
                strings: &strings,
                callees: &callees,
            },
            handle_classes: &program.stdlib_handle_teardowns,
        };
        let moved = collect_moved_out(
            &f.body,
            calls,
            TeardownFacts {
                destructors: &destructors,
                rebound_locals: &rebound_locals,
            },
        );
        let found = flag_candidates(&f.body, calls, &moved.rebindable);
        f.locals
            .iter()
            .filter(|local| found.contains(&local.id))
            .map(|local| local.name.clone())
            .collect()
    }

    /// A move in a branch of the declaring block is conditional: the case a flag
    /// exists for.
    #[test]
    fn test_flag_candidates_accepts_a_move_in_one_branch() {
        let source = format!(
            "{SINK}fn caller(n : i64) : i64 {{
    let mut a : i64[] = new i64[4];
    a[0] = 1;
    if (n > 0) {{ sink(a); }}
    return 0;
}}
"
        );
        assert_eq!(candidate_names(&source), vec!["a".to_string()]);
    }

    /// A move on every path of the declaring block needs no flag.
    #[test]
    fn test_flag_candidates_refuses_a_move_in_the_declaring_block() {
        let source = format!(
            "{SINK}fn caller() : i64 {{
    let mut a : i64[] = new i64[4];
    a[0] = 1;
    sink(a);
    return 0;
}}
"
        );
        assert!(candidate_names(&source).is_empty());
    }

    /// A second name for the storage means the flag would stand for a release
    /// another name also reaches.
    #[test]
    fn test_flag_candidates_refuses_a_name_copied_into_another() {
        let source = format!(
            "{SINK}fn caller(n : i64) : i64 {{
    let mut a : i64[] = new i64[4];
    a[0] = 1;
    let b : i64[] = a;
    if (n > 0) {{ sink(a); }}
    return b[0];
}}
"
        );
        assert!(candidate_names(&source).is_empty());
    }
}
