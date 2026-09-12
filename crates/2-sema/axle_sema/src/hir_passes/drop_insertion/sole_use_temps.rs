//! The temps a lowering puts between a producer and the place that takes it
//! over.
//!
//! Pipeline role: built once per function, before the walk, and consulted by
//! [`super::acquisition`] when it asks whether a struct literal was built from
//! storage this body obtained. Entry: the function. Exit: the local ids whose
//! value a literal may take over.
//!
//! # Why the question exists
//!
//! Nothing hands a producer straight to the field that will own it. Lowering
//! parks it first — `let t = concat(a, b);` and then `S { t: t }` — so the
//! literal's field reads a **local**, and the expression alone no longer says
//! the buffer was fresh. A class does not meet this: its constructor
//! *assigns*, and the store carries the producer. A struct is written by a
//! literal, so it meets it always, and the same declaration got two answers
//! depending on which keyword it was written under.
//!
//! # Why it is narrow, and must stay so
//!
//! A local qualifies on three counts, and the third is the one that is easy to
//! miss: the local must owe **no release of its own**. A `T[]` temp does —
//! `drop_insertion` files one at its declaration — and letting a literal take
//! its value over would put two releases on one buffer, since the literal's
//! claim joins the backing the *literal* reaches and not the one the temp
//! does. That is a double free traded for a leak, which is the wrong
//! direction of the two.
//!
//! So the set is restricted to `string` temps. That is exactly the shape the
//! question was raised for, and the shape this pass files nothing for — its
//! release, when it owes one, is `hir_analyses::ffi_string_ownership`'s and is
//! withheld the moment the value is stored into a field.

use std::collections::{HashMap, HashSet};

use axle_hir::visitor::{walk_hir_expr, walk_hir_function, walk_hir_stmt, HirVisit};
use axle_hir::{HirExpr, HirExprKind, HirFunction, HirStmt, HirStmtKind, HirType};

use axle_hir_facts::ownership::reclaim::{is_fresh_owned_alloc, FreshTemps};

/// The `string` locals of one function that a literal may take the value of.
#[derive(Default)]
pub(in crate::hir_passes) struct SoleUseTemps {
    ids: HashSet<u32>,
}

impl SoleUseTemps {
    /// Scan `f` for them: a `string` binding whose initialiser is a fresh
    /// owned allocation and which the body reads exactly once.
    ///
    /// Exactly once, not at most once: a local nothing reads is not a temp
    /// anything took over, and counting it would say a literal obtained
    /// storage no expression in it mentions.
    pub(in crate::hir_passes) fn of(f: &HirFunction) -> SoleUseTemps {
        let mut scan = Scan {
            fresh: HashSet::new(),
            reads: HashMap::new(),
        };
        walk_hir_function(&mut scan, f);
        SoleUseTemps {
            ids: scan
                .fresh
                .iter()
                .copied()
                .filter(|id| scan.reads.get(id).copied() == Some(1))
                .collect(),
        }
    }
}

impl FreshTemps for SoleUseTemps {
    fn is_sole_use_fresh(&self, local: u32) -> bool {
        self.ids.contains(&local)
    }
}

/// One walk: which `string` locals hold a fresh producer, and how many times
/// each is read.
struct Scan {
    fresh: HashSet<u32>,
    reads: HashMap<u32, usize>,
}

impl HirVisit for Scan {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            if matches!(decl.ty, HirType::String) {
                if let Some(init) = decl.init.as_ref() {
                    if is_fresh_owned_alloc(init) {
                        self.fresh.insert(decl.local.0);
                    }
                }
            }
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        // Every read, wherever it sits — an argument, a second store, a
        // return. The count is what makes "nothing else reaches this buffer"
        // a fact rather than a hope.
        if let HirExprKind::Local(id) = &expr.kind {
            if matches!(expr.ty, HirType::String) {
                *self.reads.entry(id.0).or_insert(0) += 1;
            }
        }
        walk_hir_expr(self, expr);
    }
}
