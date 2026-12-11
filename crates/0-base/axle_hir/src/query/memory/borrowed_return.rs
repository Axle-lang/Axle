//! Does a function hand back a field of its own receiver?
//!
//! One question, asked in two places that must agree: the stdlib and runtime
//! build scripts stamp the answer onto an exported function's
//! `returns_borrowed_field`, because they are the only
//! compilations that can see the body. A user compilation receives the method
//! bodiless and would otherwise classify its `string` result by signature alone
//! — "an `is_native` function returning `String` hands back a fresh malloc'd
//! buffer", which is right for a shim and wrong for a getter that returns a field
//! of its receiver (`return self.name`). Freeing that result frees the receiver's
//! own field: a glibc abort, and only when the caller *binds* the result.
//! `Exception::getMessage` is not one: the exception releases its `message` with
//! itself, so the getter hands back a copy.
//!
//! # Which way it errs
//!
//! Towards **`true`** — towards leaking. The answer is `true` as soon as *one*
//! return hands back a receiver field, even if others allocate, because the
//! caller has a single classification for the call: reading `false` on a
//! mixed-return method would free a field on the path that returns one. A
//! wrongly-`true` method leaks its result instead.

use crate::expr::{HirExpr, HirExprKind};
use crate::program::HirFunction;
use crate::stmt::{HirStmt, HirStmtKind};
use crate::visitor;
use crate::visitor::{walk_hir_function, HirVisit};

/// `true` when some `return` in `f`'s body hands back a field read off the
/// receiver — `return self.x`, or `return self.x.y`.
///
/// A field of something *else* the function happens to hold (a parameter, a
/// local) is not a receiver field: only the receiver outlives the call by
/// construction, so only its fields are the caller's use-after-free risk.
pub fn returns_receiver_field(f: &HirFunction) -> bool {
    let mut v = Finder { found: false };
    // The block result is a return in value position and is not a `HirStmt`, so
    // the walker never routes it through `visit_stmt`.
    if let Some(result) = f.body.result.as_ref() {
        v.found |= reads_receiver_field(result);
    }
    walk_hir_function(&mut v, f);
    v.found
}

struct Finder {
    found: bool,
}

impl HirVisit for Finder {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::Return(Some(value)) = &stmt.kind {
            self.found |= reads_receiver_field(value);
        }
        visitor::walk_hir_stmt(self, stmt);
    }
}

/// `true` when `expr` is a chain of field reads rooted at the receiver.
///
/// Only the addressing chain is peeled. A call, an operator, or a concatenation
/// around the field produces a *new* value the callee does not own past the
/// return, so it is not a borrow of the receiver.
fn reads_receiver_field(expr: &HirExpr) -> bool {
    let (HirExprKind::Field(f) | HirExprKind::SafeField(f)) = &expr.kind else {
        return false;
    };
    matches!(f.receiver.kind, HirExprKind::SelfExpr) || reads_receiver_field(&f.receiver)
}
