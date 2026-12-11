//! The locals whose release a body performs somewhere other than their scope
//! exit, read off the source in **one walk**.
//!
//! # Pipeline role
//!
//! Three facts gate the same decision — *must this binding's scope exit stay
//! silent?* — and one walk reads all three, so they cannot disagree on a wrapper:
//!
//! * a `drop` written inside a `defer` or a `finally`: that body runs at every
//!   exit that leaves its frame, so no position in the statement order says
//!   where the `drop` takes effect. One shape is left out, because a position
//!   does say it: a `drop local` written directly in a `defer` body, of a
//!   local declared earlier in the block holding the `defer`, freed by no other
//!   deferred body, and stored into only by statements of that same block
//!   written before the `defer`. The `defer` registers where it stands, so the
//!   drop takes effect there for every later exit, and the walk lowers it at
//!   that point (`Walker::lower_deferred_drops`): the value it reaches is the
//!   last one those stores left, and each value they displaced goes through
//!   the store's own reclaim. A store in a branch or after the `defer` would
//!   leave the drop reaching one of several values, so such a local stays
//!   withheld. A `finally`
//!   written in that block is the same shape: it runs on every way out of its
//!   `try`, so the drop takes effect where the `try` begins
//!   (`Walker::settle_finally_drops`);
//! * the operand of an `own ↔ Shared` transition (`ShareOwned`,
//!   `TryUnwrapShared`), whose lowering releases the storage itself;
//! * the receiver of a raw-index read (`inp.rawHandle()`): past that call the
//!   registry index is a number nothing in the HIR follows, so the scope cannot
//!   name its holder.
//!
//! # Entry / exit invariants
//!
//! Entry: any block, the callee table, and the set of callees that read a
//! handle's raw index. Exit: three sets of locals, each seen through the
//! transparent wrappers [`HirExpr::peel_transparent`] strips (`*&x` is the same
//! release). Pure: nothing is stamped.
//!
//! # Which way it errs
//!
//! Every answer withholds a scope-exit release outright, which costs a leak on
//! a path the other release does not run, never a second release.
//!
//! A handle whose index merely passes through an integer and is never stored
//! keeps its slot to the end of the program, where releasing it under a live
//! reader hands the same `i64` back twice — a double free — so the raw-index
//! verdict errs the same way.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::LocalId;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_block, walk_hir_stmt, HirVisit};

use crate::ownership::retention::OwnershipFacts;

/// What one walk of a body found; see the module doc for each set.
#[derive(Debug, Default)]
pub struct ReleasedElsewhere {
    /// Released by a `drop` inside a `defer` or a `finally`, except the drops
    /// the walk places where their `defer` registers (see the module doc).
    pub freed_by_deferred_body: HashSet<LocalId>,
    /// Consumed by an `own ↔ Shared` transition.
    pub consumed_by_transition: HashSet<LocalId>,
    /// Receivers of a raw-index read.
    pub index_escaped: HashSet<LocalId>,
}

impl ReleasedElsewhere {
    /// Walk `body` once. `raw_index_fns` holds the callees keyed off
    /// [`axle_hir_core::naming::HANDLE_RAW_INDEX_METHOD`]: the operation is named, not
    /// shaped, because it is defined by what it does to ownership and not by any
    /// signature.
    pub fn of_body(body: &HirBlock, facts: &OwnershipFacts, raw_index_fns: &HashSet<u32>) -> Self {
        let mut walk = BodyWalk {
            found: Self::default(),
            facts,
            raw_index_fns,
            deferred_frees: HashMap::new(),
            in_place: HashMap::new(),
            stores: HashMap::new(),
        };
        walk.visit_block(body);
        let placed: HashSet<LocalId> = walk
            .in_place
            .iter()
            .filter(|(local, _)| walk.deferred_frees.get(*local) == Some(&1))
            .filter(|(local, settled)| walk.stores_of(**local) == **settled)
            .map(|(local, _)| *local)
            .collect();
        let mut found = walk.found;
        found.freed_by_deferred_body = walk
            .deferred_frees
            .into_keys()
            .filter(|local| !placed.contains(local))
            .collect();
        found
    }
}

struct BodyWalk<'a> {
    found: ReleasedElsewhere,
    facts: &'a OwnershipFacts,
    raw_index_fns: &'a HashSet<u32>,
    /// How many `drop`s inside deferred bodies name each local.
    deferred_frees: HashMap<LocalId, usize>,
    /// The locals a `drop` written directly in a `defer` body names, declared
    /// earlier in the block holding that `defer`, each with how many stores
    /// written as statements of that block precede the `defer`.
    in_place: HashMap<LocalId, usize>,
    /// How many stores write each local after its declaration, anywhere.
    stores: HashMap<LocalId, usize>,
}

impl HirVisit for BodyWalk<'_> {
    /// `declared` maps each local this block declares to how many of its
    /// statements have stored into it so far.
    fn visit_block(&mut self, block: &HirBlock) {
        let mut declared: HashMap<LocalId, usize> = HashMap::new();
        for stmt in &block.stmts {
            match &stmt.kind {
                HirStmtKind::VariableDecl(decl) => {
                    declared.insert(decl.local, 0);
                }
                HirStmtKind::Expression(value) => {
                    let stored = value
                        .written_local()
                        .and_then(|local| declared.get_mut(&local));
                    if let Some(count) = stored {
                        *count += 1;
                    }
                }
                HirStmtKind::Defer(body) => {
                    self.note_in_place(direct_frees(body), &declared);
                    self.collect_frees_in_stmt(body);
                }
                HirStmtKind::TryCatch(tc) => {
                    if let Some(finally_block) = &tc.finally_block {
                        let direct = finally_block.stmts.iter().filter_map(freed_by).collect();
                        self.note_in_place(direct, &declared);
                        self.collect_frees_in_block(finally_block);
                    }
                }
                _ => {}
            }
        }
        walk_hir_block(self, block);
    }

    fn visit_expr_post(&mut self, expr: &HirExpr) {
        if let Some(target) = expr.written_local() {
            *self.stores.entry(target).or_default() += 1;
        }
        let transition = match &expr.kind {
            HirExprKind::ShareOwned(inner) => Some(inner.as_ref()),
            HirExprKind::TryUnwrapShared(unwrap) => Some(unwrap.inner.as_ref()),
            _ => None,
        };
        if let Some(local) = transition.and_then(HirExpr::peel_to_local) {
            self.found.consumed_by_transition.insert(local);
        }
        self.note_raw_index_read(expr);
    }
}

impl BodyWalk<'_> {
    /// Record each of `freed` this block declared, with the stores its
    /// statements made before the deferred body that frees it.
    fn note_in_place(&mut self, freed: Vec<LocalId>, declared: &HashMap<LocalId, usize>) {
        for local in freed {
            if let Some(stores_before) = declared.get(&local) {
                self.in_place.insert(local, *stores_before);
            }
        }
    }

    /// How many stores write `local` anywhere in the body.
    fn stores_of(&self, local: LocalId) -> usize {
        self.stores.get(&local).copied().unwrap_or(0)
    }

    /// The receiver is the first argument. Only a local is recorded: a borrowed
    /// parameter is withheld already as caller-owned, and an `own` one reaches
    /// the walk through the entry binding the pass mints, a local like any other.
    fn note_raw_index_read(&mut self, expr: &HirExpr) {
        let HirExprKind::Call(call) = &expr.kind else {
            return;
        };
        let reads_the_index = self
            .facts
            .resolve(&call.target)
            .is_some_and(|callee| self.raw_index_fns.contains(&callee));
        if !reads_the_index {
            return;
        }
        if let Some(local) = call.args.first().and_then(HirExpr::peel_to_local) {
            self.found.index_escaped.insert(local);
        }
    }

    fn collect_frees_in_stmt(&mut self, stmt: &HirStmt) {
        let mut frees = FreedLocals::default();
        frees.visit_stmt(stmt);
        self.count_deferred_frees(frees.freed);
    }

    fn collect_frees_in_block(&mut self, block: &HirBlock) {
        let mut frees = FreedLocals::default();
        frees.visit_block(block);
        self.count_deferred_frees(frees.freed);
    }

    fn count_deferred_frees(&mut self, freed: Vec<LocalId>) {
        for local in freed {
            *self.deferred_frees.entry(local).or_default() += 1;
        }
    }
}

/// The locals a `drop` written as a statement of the deferred `body` itself
/// names: the body, or one of the statements of the block it is.
fn direct_frees(body: &HirStmt) -> Vec<LocalId> {
    match &body.kind {
        HirStmtKind::Block(block) => block.stmts.iter().filter_map(freed_by).collect(),
        _ => freed_by(body).into_iter().collect(),
    }
}

/// The local `stmt` drops, when it is a `drop local`.
fn freed_by(stmt: &HirStmt) -> Option<LocalId> {
    match &stmt.kind {
        HirStmtKind::Free(operand) => operand.peel_to_local(),
        _ => None,
    }
}

/// Every local a `drop` names, anywhere under the node it is pointed at, once
/// per `drop`.
#[derive(Default)]
struct FreedLocals {
    freed: Vec<LocalId>,
}

impl HirVisit for FreedLocals {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::Free(operand) = &stmt.kind {
            if let Some(local) = operand.peel_to_local() {
                self.freed.push(local);
            }
        }
        walk_hir_stmt(self, stmt);
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId};
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::{HirAssignExpr, HirExpr, HirExprKind, HirLValue};
    use axle_hir::program::HirProgram;
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirVariableDecl};

    use std::collections::HashSet;

    use super::ReleasedElsewhere;
    use crate::ownership::retention::OwnershipFacts;
    use crate::test_support::analyze_code;

    /// The names of the locals of `probe` that a deferred body releases.
    fn freed_by_deferred(body: &str) -> Vec<String> {
        let source = format!(
            "fn probe() : void {{\n{body}\n}}\n\nfn main() : i32 {{ probe(); return 0; }}\n"
        );
        let program: HirProgram = analyze_code(&source).expect("the fixture must compile");
        let probe = program
            .functions
            .iter()
            .find(|f| f.name == "probe")
            .expect("`probe`");
        let facts = OwnershipFacts::build(&program);
        let found = ReleasedElsewhere::of_body(&probe.body, &facts, &HashSet::new());
        let freed = found.freed_by_deferred_body;
        let mut names: Vec<String> = probe
            .locals
            .iter()
            .filter(|l| freed.contains(&l.id))
            .map(|l| l.name.clone())
            .collect();
        names.sort();
        names
    }

    /// A deferred body is consumed by the pass that reads this fact, so no
    /// lowered program still holds one: the shape is staged by hand, and only the
    /// walk over it is under test.
    fn staged_free(local: u32) -> HirStmt {
        let operand = HirExpr::new(
            HirNodeId::new(1),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Local(LocalId::new(local)),
        );
        HirStmt::new(HirStmtKind::Free(operand), Span::dummy())
    }

    fn walk_staged(block: &HirBlock) -> ReleasedElsewhere {
        let program = analyze_code("fn main() : i32 { return 0; }").expect("fixture compiles");
        let facts = OwnershipFacts::build(&program);
        ReleasedElsewhere::of_body(block, &facts, &HashSet::new())
    }

    const DEFERRED_LOCAL: u32 = 7;
    const PLAIN_LOCAL: u32 = 8;

    #[test]
    fn test_drop_written_inside_a_defer_is_reported() {
        let deferred = HirStmt::new(
            HirStmtKind::Defer(Box::new(staged_free(DEFERRED_LOCAL))),
            Span::dummy(),
        );
        let block = HirBlock {
            stmts: vec![deferred, staged_free(PLAIN_LOCAL)],
            ..HirBlock::default()
        };
        let found = walk_staged(&block);
        assert!(found
            .freed_by_deferred_body
            .contains(&LocalId::new(DEFERRED_LOCAL)));
        assert!(!found
            .freed_by_deferred_body
            .contains(&LocalId::new(PLAIN_LOCAL)));
    }

    fn staged_decl(local: u32) -> HirStmt {
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(local),
                name: format!("v{local}"),
                ty: HirType::I32,
                mutability: Default::default(),
                init: None,
            }),
            Span::dummy(),
        )
    }

    fn staged_defer(body: HirStmt) -> HirStmt {
        HirStmt::new(HirStmtKind::Defer(Box::new(body)), Span::dummy())
    }

    fn staged_block(stmts: Vec<HirStmt>) -> HirStmt {
        HirStmt::new(
            HirStmtKind::Block(HirBlock {
                stmts,
                ..HirBlock::default()
            }),
            Span::dummy(),
        )
    }

    fn walk_body(stmts: Vec<HirStmt>) -> ReleasedElsewhere {
        walk_staged(&HirBlock {
            stmts,
            ..HirBlock::default()
        })
    }

    /// A `drop` written directly in a `defer` of the block declaring its local
    /// takes effect where the `defer` registers: the walk places it, and the
    /// pre-walk withholds nothing.
    #[test]
    fn test_drop_directly_in_a_defer_of_the_declaring_block_is_left_to_the_walk() {
        let found = walk_body(vec![
            staged_decl(DEFERRED_LOCAL),
            staged_defer(staged_block(vec![staged_free(DEFERRED_LOCAL)])),
        ]);
        assert!(found.freed_by_deferred_body.is_empty());
    }

    /// A `drop` nested deeper in the deferred body runs on some exits only.
    #[test]
    fn test_drop_nested_in_a_deferred_body_is_reported() {
        let nested = staged_block(vec![staged_block(vec![staged_free(DEFERRED_LOCAL)])]);
        let found = walk_body(vec![staged_decl(DEFERRED_LOCAL), staged_defer(nested)]);
        assert!(found
            .freed_by_deferred_body
            .contains(&LocalId::new(DEFERRED_LOCAL)));
    }

    /// Two deferred bodies dropping one local leave no single point where its
    /// release ends.
    #[test]
    fn test_drop_in_two_deferred_bodies_is_reported() {
        let found = walk_body(vec![
            staged_decl(DEFERRED_LOCAL),
            staged_defer(staged_free(DEFERRED_LOCAL)),
            staged_defer(staged_free(DEFERRED_LOCAL)),
        ]);
        assert!(found
            .freed_by_deferred_body
            .contains(&LocalId::new(DEFERRED_LOCAL)));
    }

    /// `v<local> = 0;` as a statement.
    fn staged_store(local: u32) -> HirStmt {
        let value = HirExpr::new(
            HirNodeId::new(2),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(0),
        );
        let store = HirExpr::new(
            HirNodeId::new(3),
            Span::dummy(),
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(local)),
                value: Box::new(value),
            }),
        );
        HirStmt::new(HirStmtKind::Expression(store), Span::dummy())
    }

    /// A store written as a statement of the declaring block before the
    /// `defer` leaves the drop one value to reach: the last one stored. The
    /// walk places it, and the displaced value goes through the store.
    #[test]
    fn test_drop_directly_in_a_defer_after_a_store_of_the_declaring_block_is_left_to_the_walk() {
        let found = walk_body(vec![
            staged_decl(DEFERRED_LOCAL),
            staged_store(DEFERRED_LOCAL),
            staged_defer(staged_block(vec![staged_free(DEFERRED_LOCAL)])),
        ]);
        assert!(found.freed_by_deferred_body.is_empty());
    }

    /// A store after the `defer` changes the value the registered drop reaches
    /// once the frame is left: the local stays withheld.
    #[test]
    fn test_drop_directly_in_a_defer_before_a_store_is_reported() {
        let found = walk_body(vec![
            staged_decl(DEFERRED_LOCAL),
            staged_defer(staged_block(vec![staged_free(DEFERRED_LOCAL)])),
            staged_store(DEFERRED_LOCAL),
        ]);
        assert!(found
            .freed_by_deferred_body
            .contains(&LocalId::new(DEFERRED_LOCAL)));
    }

    /// A store in a branch leaves the drop reaching one of two values: the
    /// local stays withheld.
    #[test]
    fn test_drop_directly_in_a_defer_after_a_store_in_a_branch_is_reported() {
        let found = walk_body(vec![
            staged_decl(DEFERRED_LOCAL),
            staged_block(vec![staged_store(DEFERRED_LOCAL)]),
            staged_defer(staged_block(vec![staged_free(DEFERRED_LOCAL)])),
        ]);
        assert!(found
            .freed_by_deferred_body
            .contains(&LocalId::new(DEFERRED_LOCAL)));
    }

    #[test]
    fn test_drop_outside_every_deferred_body_is_not_reported() {
        let names = freed_by_deferred(
            "var a : i32[] = new i32[20000];\n    a[0] = 1;\n    try { a[0] = 2; } finally { a[0] = 3; }\n    drop a;",
        );
        assert!(names.is_empty());
    }
}
