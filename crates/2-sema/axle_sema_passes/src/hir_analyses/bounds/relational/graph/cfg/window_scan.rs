//! The machine-window scan: every term a body reads or writes, noted with the
//! integer type of the expression that names it.
//!
//! A separate full walk rather than a side effect of the spine, because a window
//! is a property of the term and not of the node: an operand read only behind a
//! barrier (inside a call argument, a branch condition) types its term as surely
//! as one on the spine. Missing a site only withholds a ceiling.
//!
//! Entry: a function body, before the build walks it. Exit: [`Cfg`]'s windows
//! hold the type of every term an expression spelled, which the flow turns into
//! window edges at every node.

use std::collections::HashSet;

use axle_common::limits;
use axle_hir_core::ids::{LocalId, ParamId};
use axle_interval::Interval;

use axle_hir::expr::HirExpr;
use axle_hir::stmt::HirBlock;
use axle_hir::visitor::{walk_hir_expr, HirVisit};

use axle_sema_kernel::relational::TypeWindows;

use super::Cfg;
use crate::hir_analyses::relational::domain::decompose::{len_term_of, operand_term};
use crate::hir_analyses::relational::domain::terms::Term;
use crate::hir_analyses::relational::graph::extract::lvalue_term;

impl Cfg<'_> {
    /// Notes the window of every term `body` names (Build only: Stamp re-walks
    /// the identical body and needs no fact).
    pub(super) fn note_windows(&mut self, body: &HirBlock) {
        if !self.mode.is_build() {
            return;
        }
        let mut scan = WindowScan {
            windows: &mut self.windows,
            self_aliases: &self.self_aliases,
            receiver: self.receiver,
        };
        scan.visit_block(body);
    }
}

/// The walk, holding the build's windows and what decides which term an
/// expression names: the receiver and the locals proven to alias it.
struct WindowScan<'s> {
    windows: &'s mut TypeWindows<Term>,
    self_aliases: &'s HashSet<LocalId>,
    receiver: Option<ParamId>,
}

impl WindowScan<'_> {
    /// Notes what `expr`'s type says of the terms it names: the integer window
    /// of the term it reads or writes, or the header window of its length when
    /// it is an array.
    fn note(&mut self, expr: &HirExpr) {
        if expr.ty.is_array() {
            if let Some(length) = len_term_of(expr, self.receiver) {
                self.windows
                    .note(length, Interval::of_kind(limits::ARRAY_HEADER_KIND));
            }
            return;
        }
        let Some(kind) = expr.ty.int_kind() else {
            return;
        };
        // A store is typed by its target, so the target takes the window.
        let term = match expr.lvalue_write_target() {
            Some(target) => lvalue_term(target, self.self_aliases, self.receiver),
            None => operand_term(expr, self.receiver),
        };
        if let Some(term) = term {
            self.windows.note(term, Interval::of_kind(kind));
        }
    }
}

impl HirVisit for WindowScan<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        self.note(expr);
        walk_hir_expr(self, expr);
    }
}
