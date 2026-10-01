//! The temps a lowering puts between a producer and the place that takes it over.
//!
//! Built once per function before the walk, consulted by [`super::acquisition`]
//! when it asks whether a struct literal was built from storage this body
//! obtained. Nothing hands a producer straight to its owning field: lowering parks
//! it first (`let t = concat(a, b);` then `S { t: t }`), so the field reads a
//! local. A class's constructor *assigns* and carries the producer; a struct
//! literal meets the question always.
//!
//! The set is narrow and must stay so: a qualifying local owes **no release of
//! its own**. A `T[]` temp does — `drop_insertion` files one at its declaration —
//! and letting a literal take its value over would put two releases on one buffer,
//! since the literal's claim joins the backing the *literal* reaches and not the
//! temp's. That is a double free traded for a leak, the wrong direction of the
//! two. So only `string` temps qualify — the shape the question was raised for,
//! and the one this pass files nothing for: its release, when owed, is
//! `hir_analyses::ffi_string_ownership`'s and is withheld the moment the value is
//! stored into a field.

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
