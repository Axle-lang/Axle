//! Which values of a function are views of an exception's `message`.
//!
//! A read of the field is a view of a buffer that dies with the exception. A
//! local initialised from one inherits the status, so the question "does this
//! value leave the handler as a view?" has one answer wherever it is asked.
//!
//! Two read shapes name the field, and both are views: `e.message`, asked of
//! the predicate `ExceptionMessages` owns, and `e?.message`, the same read
//! behind the null guard. A binding of either view type — the buffer or its
//! `string | null` form — is the view under another name.
//!
//! Entry: the function before the pass rewrites it. Exit: a read-only set.

use std::collections::HashSet;

use axle_common::abi::EXCEPTION_MESSAGE_FIELD_INDEX;
use axle_hir_core::ids::LocalId;
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirExpr, HirExprKind, HirFieldExpr};
use axle_hir::program::HirFunction;
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_function, walk_hir_stmt, HirVisit};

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
    ///
    /// The nullable lift sema wraps around a value stored in a `string | null`
    /// slot is transparent: the lift changes the slot's shape, not where the
    /// buffer came from.
    pub(super) fn is_view(&self, leaf: &HirExpr) -> bool {
        let leaf = leaf.peel_nullable_wrap();
        match &leaf.kind {
            HirExprKind::Local(id) => self.locals.contains(id),
            HirExprKind::SafeField(field) => self.guarded_message_read(leaf, field),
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

    /// `e?.message` — the message read behind the null guard.
    ///
    /// The predicate that classifies a read names the `.` form; the guarded
    /// read is the same field of the same class, recognised here.
    ///
    /// The copy is owed only where the receiver cannot be null.
    /// `__string_clone` maps a null source to the empty string, so wrapping a
    /// guarded read on a nullable receiver would turn its `null` into a
    /// message — a wrong value nothing reports. A receiver that cannot be null
    /// is the one this can detach exactly; the other keeps the pointer the
    /// guard already yields.
    fn guarded_message_read(&self, leaf: &HirExpr, field: &HirFieldExpr) -> bool {
        !matches!(field.receiver.ty, HirType::Nullable(_))
            && field.index == EXCEPTION_MESSAGE_FIELD_INDEX
            && leaf.ty.peel_nullable().is_string()
            && (self.messages.is_exception(field.origin)
                || field
                    .receiver
                    .ty
                    .peel_class_id()
                    .is_some_and(|class| self.messages.is_exception(class)))
    }
}

/// One round of the fixpoint: every view-typed local declared from a view joins.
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
            if from_view && decl.ty.carries_string() {
                self.views.locals.insert(decl.local);
            }
        }
        walk_hir_stmt(self, stmt);
    }
}
