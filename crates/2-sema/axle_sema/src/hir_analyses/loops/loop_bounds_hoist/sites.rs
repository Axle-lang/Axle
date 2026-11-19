//! Every guarded access of a nest, read as a canonical recurrence.
//!
//! The walk follows the nest's own structure: each level's body statement by
//! statement, so every access knows the top-level position it sits at in each
//! enclosing level — which is what a cursor's phase and a derived local's
//! visibility are read against ([`axle_hir_facts::loops::canon`]). A level's
//! loop statement is entered as that level; any other nested loop, branch or
//! block is walked as part of the statement that holds it.
//!
//! An access is an element read or store, or a checked word read
//! (`getU32BE`), whose index is the address of its first byte and which spans
//! its word's bytes.
//!
//! An access is a site when its guard is still `Checked`, its receiver is an
//! array place the region neither rebinds nor declares, and it names a length
//! the precheck can read. Its index may still have no canonical form; such a
//! site keeps its guard.
//!
//! Code that may run at another time than the statement holding it — a lambda,
//! a closure, an async block, a spawned task, a `defer` — is not walked: a
//! position read there says nothing about when its index is formed.

use std::collections::HashSet;

use axle_hir::visitor::{walk_hir_expr, walk_hir_lvalue, walk_hir_stmt, HirVisit};
use axle_hir::{
    BoundsCheckPolicy, HirBlock, HirExpr, HirExprKind, HirLValue, HirLenSource, HirNodeId, HirStmt,
    HirStmtKind, LocalId,
};

use axle_hir_facts::loops::canon::Canon;
use axle_sema_kernel::induction::LevelId;

use super::keys::{array_key, declared_in_body, is_mutated, ArrayKey};
use super::nest::{Nest, Positions, OUTERMOST};
use super::unconditional::{access_id, checked_word_read, AccessId};
use super::writes::Mutated;

/// One guarded access of the nest.
pub(super) struct Site {
    pub(super) id: AccessId,
    /// The node the decision journal reports the access at.
    pub(super) node: HirNodeId,
    /// The innermost level the access sits in.
    pub(super) level: LevelId,
    /// Each level's top-level position at the access.
    pub(super) positions: Positions,
    pub(super) key: ArrayKey,
    pub(super) receiver: HirExpr,
    pub(super) len_source: HirLenSource,
    pub(super) idx: HirExpr,
    /// `None` when the index has no canonical form.
    pub(super) canon: Option<Canon>,
    pub(super) unconditional: bool,
    /// Elements the access spans from its index: 1, or a word read's bytes.
    pub(super) extent: u32,
}

/// The region facts a site is judged against.
pub(super) struct SiteEnv<'a> {
    pub(super) mutated: &'a Mutated<'a>,
    pub(super) declared: &'a HashSet<LocalId>,
    pub(super) invariant: &'a dyn Fn(&HirExpr) -> bool,
}

/// The sites of `nest`, in walk order.
pub(super) fn collect(nest: &Nest<'_>, env: &SiteEnv<'_>) -> Vec<Site> {
    let mut walk = SiteWalk {
        nest,
        env,
        level: OUTERMOST,
        positions: Positions::of(nest),
        sites: Vec::new(),
    };
    walk.level_body(OUTERMOST);
    walk.sites
}

struct SiteWalk<'n, 'h, 'e> {
    nest: &'n Nest<'h>,
    env: &'e SiteEnv<'e>,
    level: LevelId,
    positions: Positions,
    sites: Vec<Site>,
}

impl SiteWalk<'_, '_, '_> {
    fn level_body(&mut self, level: LevelId) {
        let body: &HirBlock = self.nest.level(level).body;
        for (position, stmt) in body.stmts.iter().enumerate() {
            self.positions.set(level, position);
            match self.nest.child_at(level, position) {
                Some(child) => self.enter(child, stmt),
                None => self.visit_stmt(stmt),
            }
        }
        if let Some(tail) = &body.result {
            self.positions.set(level, body.stmts.len());
            self.visit_expr(tail);
        }
    }

    /// The loop statement of `child`: its range is evaluated at the parent's
    /// level, its body is the child's.
    fn enter(&mut self, child: LevelId, stmt: &HirStmt) {
        if let HirStmtKind::ForOf(fo) = &stmt.kind {
            self.visit_expr(&fo.iterable);
        }
        let parent = self.level;
        self.level = child;
        self.level_body(child);
        self.level = parent;
    }

    fn note(&mut self, node: HirNodeId, access: Access<'_>) {
        let Access {
            receiver,
            idx,
            check,
            len_source,
            extent,
        } = access;
        if !matches!(check, BoundsCheckPolicy::Checked)
            || matches!(len_source, HirLenSource::Unknown)
        {
            return;
        }
        let Some(key) = array_key(receiver) else {
            return;
        };
        if is_mutated(&key, self.env.mutated) || declared_in_body(&key, self.env.declared) {
            return;
        }
        let path = self.nest.path(self.level);
        let canon = self
            .nest
            .canonicalizer(&path, &self.positions, self.env.invariant)
            .canon(idx);
        let id = access_id(idx);
        self.sites.push(Site {
            id,
            node,
            level: self.level,
            positions: self.positions.clone(),
            key,
            receiver: receiver.clone(),
            len_source,
            idx: idx.clone(),
            canon,
            unconditional: self.nest.level(self.level).unconditional.contains(&id),
            extent,
        });
    }
}

/// One indexed access, as both the expression and the lvalue form present it.
struct Access<'a> {
    receiver: &'a HirExpr,
    idx: &'a HirExpr,
    check: BoundsCheckPolicy,
    len_source: HirLenSource,
    /// Elements the access spans from its index.
    extent: u32,
}

/// Whether `kind` holds code that runs at another time than its statement.
fn runs_elsewhere(kind: &HirExprKind) -> bool {
    matches!(
        kind,
        HirExprKind::Lambda(_)
            | HirExprKind::Closure(_)
            | HirExprKind::AsyncBlock(_)
            | HirExprKind::Spawn(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_)
    )
}

impl HirVisit for SiteWalk<'_, '_, '_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if matches!(stmt.kind, HirStmtKind::Defer(_)) {
            return;
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if runs_elsewhere(&expr.kind) {
            return;
        }
        match &expr.kind {
            HirExprKind::Index(i) => self.note(
                expr.id,
                Access {
                    receiver: &i.receiver,
                    idx: &i.idx,
                    check: i.check.value,
                    len_source: i.len_source,
                    extent: 1,
                },
            ),
            HirExprKind::Call(call) => {
                if let Some(word) = checked_word_read(call) {
                    self.note(
                        expr.id,
                        Access {
                            receiver: word.buffer,
                            idx: word.idx,
                            check: BoundsCheckPolicy::Checked,
                            len_source: word.len_source,
                            extent: word.bytes,
                        },
                    );
                }
            }
            _ => {}
        }
        walk_hir_expr(self, expr);
    }

    fn visit_lvalue(&mut self, lvalue: &HirLValue) {
        if let HirLValue::Index {
            receiver,
            idx,
            check,
            len_source,
            ..
        } = lvalue
        {
            self.note(
                receiver.id,
                Access {
                    receiver,
                    idx,
                    check: check.value,
                    len_source: *len_source,
                    extent: 1,
                },
            );
        }
        walk_hir_lvalue(self, lvalue);
    }
}
