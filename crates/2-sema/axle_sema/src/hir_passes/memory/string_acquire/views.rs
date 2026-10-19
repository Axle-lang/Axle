//! Which values of a function are views of an exception's `message`.
//!
//! A read of the field is a view of a buffer that dies with the exception. A
//! local initialised from one inherits the status, so the question "does this
//! value leave the handler as a view?" has one answer wherever it is asked.
//!
//! Entry: the function before the pass rewrites it. Exit: a read-only set.

use std::collections::HashSet;

use axle_hir::visitor::{walk_hir_function, walk_hir_stmt, HirVisit};
use axle_hir::{HirExpr, HirExprKind, HirFunction, HirStmt, HirStmtKind, LocalId};

use crate::hir_passes::memory::exception_message::ExceptionMessages;

/// The `string` locals of one function that hold a view of a message.
pub(super) struct MessageViews<'a> {
    messages: &'a ExceptionMessages,
    locals: HashSet<LocalId>,
}

impl<'a> MessageViews<'a> {
    /// The views of `f`: a fixpoint, since a local may be initialised from a
    /// view local declared in another block.
    pub(super) fn of(f: &HirFunction, messages: &'a ExceptionMessages) -> Self {
        let mut views = Self {
            messages,
            locals: HashSet::new(),
        };
        loop {
            let before = views.locals.len();
            walk_hir_function(&mut Inherit { views: &mut views }, f);
            if views.locals.len() == before {
                return views;
            }
        }
    }

    /// `true` when `leaf` is a message read or a read of a view local.
    pub(super) fn is_view(&self, leaf: &HirExpr) -> bool {
        match &leaf.kind {
            HirExprKind::Local(id) => self.locals.contains(id),
            _ => self.messages.is_message_read(leaf),
        }
    }

    /// `true` when any leaf of `value` is a view: once the value leaves the
    /// handler, it may name a buffer the exception frees.
    pub(super) fn holds_view(&self, value: &HirExpr) -> bool {
        value
            .value_leaves()
            .into_iter()
            .any(|leaf| self.is_view(leaf))
    }
}

/// One round of the fixpoint: every `string` local declared from a view joins.
struct Inherit<'v, 'a> {
    views: &'v mut MessageViews<'a>,
}

impl HirVisit for Inherit<'_, '_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            let from_view = decl
                .init
                .as_ref()
                .is_some_and(|init| self.views.holds_view(init));
            if from_view && decl.ty.is_string() {
                self.views.locals.insert(decl.local);
            }
        }
        walk_hir_stmt(self, stmt);
    }
}
