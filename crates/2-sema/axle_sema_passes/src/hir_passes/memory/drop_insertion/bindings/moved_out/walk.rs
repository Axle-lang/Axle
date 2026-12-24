//! The move collector's descent: one arm per HIR variant, each saying whether
//! the node hands a source local to a new owner.
//!
//! Split from the rules in [`super`]: this file answers *where* a local can
//! leave, the parent answers *what* leaving means and how the doors are
//! counted. The enumeration is exhaustive on purpose, so a new
//! `HirExprKind` breaks the build here and forces a move-or-not decision.

use std::mem;

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};

use super::MovedOutCollector;

impl HirVisit for MovedOutCollector<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(d) = &stmt.kind {
            self.declared_in.insert(d.local, self.open_block);
            if let Some(init) = &d.init {
                self.note_held_by(d.local, init);
            }
            let outer = self.declaring.replace(d.local);
            walk_hir_stmt(self, stmt);
            self.declaring = outer;
            return;
        }
        if let HirStmtKind::Expression(expr) = &stmt.kind {
            self.count_spine(expr);
            self.forget_what_a_store_replaces(expr);
        }
        // A deferred statement is scheduled onto the exits, not walked where it
        // is written.
        let deferred = matches!(stmt.kind, HirStmtKind::Defer(_));
        if deferred {
            self.unseen_depth += 1;
        }
        walk_hir_stmt(self, stmt);
        if deferred {
            self.unseen_depth -= 1;
        }
    }

    /// A block's tail is a statement the walk reads too: a store parked there is
    /// lifted into the statement list, and any other tail is noted in place.
    fn visit_block(&mut self, block: &HirBlock) {
        if let Some(result) = &block.result {
            self.count_spine(result);
        }
        self.blocks_opened = self.blocks_opened.next();
        let outer = mem::replace(&mut self.open_block, self.blocks_opened);
        walk_hir_block(self, block);
        self.open_block = outer;
    }

    /// Rebinding a local (`h = new Holder(..)`) allocates into the same slot a
    /// declaration would, so the site must answer the teardown question about
    /// that local too. Mirrors [`Self::visit_stmt`]; the default `visit_expr`
    /// contract (walk, then fire the post hook) is reproduced by hand because
    /// overriding it takes ownership of both halves.
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Assign(a) = &expr.kind {
            if let HirLValue::Local(id) = &a.target {
                self.note_held_by(*id, &a.value);
                let outer = self.declaring.replace(*id);
                walk_hir_expr(self, expr);
                self.declaring = outer;
                self.visit_expr_post(expr);
                return;
            }
        }
        let opaque = expr.kind.runs_apart_from_its_statement();
        if opaque {
            self.opaque_depth += 1;
        }
        walk_hir_expr(self, expr);
        if opaque {
            self.opaque_depth -= 1;
        }
        self.visit_expr_post(expr);
    }

    fn visit_expr_post(&mut self, expr: &HirExpr) {
        self.count_doors(expr);
        match &expr.kind {
            HirExprKind::Prefetch(_) => {}
            HirExprKind::Call(call) => {
                for (index, arg) in call.args.iter().enumerate() {
                    if self.calls.keeps_argument(expr, index) {
                        self.move_what_literals_hold(arg);
                    }
                }
                for id in self.calls.moved_arguments(expr) {
                    self.note_departure(id);
                    *self.call_departures.entry(id).or_default() += 1;
                }
            }

            // `new Class(args)` at any tier: a value parameter parked in a field
            // outlives the call, so a scope-exit free of the source would
            // double-free — the `own`-argument rule, independent of where the
            // object lives.
            HirExprKind::HeapAlloc(_)
            | HirExprKind::StackAlloc(_)
            | HirExprKind::SharedAlloc(_)
            | HirExprKind::ArenaAlloc(_) => self.note_ctor_args(expr),

            // An argument handed to the task (or left open for it) is the
            // worker's to release; codegen reads the same stamp.
            HirExprKind::Spawn(spawn) => {
                if let HirExprKind::Local(id) = spawn.call.kind {
                    self.move_beyond_calls(id);
                }
                for (index, arg) in spawn.launch_args().iter().enumerate() {
                    let handover = spawn.arg_handover(index);
                    if let HirExprKind::Local(id) = arg.kind {
                        if handover.frame_gives_up() {
                            self.move_beyond_calls(id);
                        }
                    }
                }
            }

            // A local moved into an enum payload is owned by the enum value and
            // released by its `DropEnumPayload`; the escape pass keeps it
            // heap-resident, so a scope-exit free of the source would
            // double-free.
            //
            // Exception — a strong-refcounted (`Shared`) payload is co-owned,
            // not moved: `refcount_balance` raises an inc at this `EnumCtor` and
            // the source keeps its dec, balanced against the enum's
            // `DropEnumPayload`; marking it moved leaks.
            HirExprKind::EnumCtor { payload, .. } => {
                for arg in payload {
                    if arg.ty.is_strong_refcounted() {
                        continue;
                    }
                    self.move_what_literals_hold(arg);
                    if let Some(id) = arg.peel_to_local() {
                        self.move_beyond_calls(id);
                    }
                }
            }

            // A local stored into a place that outlives the binding (a field,
            // an array slot, through a pointer) is owned by that location; the
            // escape pass keeps it heap-resident, so a scope-exit free here too
            // would double-free.
            HirExprKind::Assign(a)
                if matches!(
                    a.target,
                    HirLValue::Field { .. } | HirLValue::Index { .. } | HirLValue::Deref(_)
                ) =>
            {
                // Seen through the wrappers that name the same storage: a buffer
                // stored into a `T | null` field arrives as `a as T | null`, and
                // reading only a bare local left the scope releasing storage the
                // field's owner releases too.
                self.move_what_literals_hold(&a.value);
                if let Some(id) = a.value.peel_to_local() {
                    self.move_beyond_calls(id);
                }
            }

            // Not an ownership-transferring position for a source local, so a
            // scope-exit free stays correct. Enumerated (not `_`) so a new
            // variant that moves a local outliving its binding breaks this
            // match.
            HirExprKind::IntLiteral(_)
            | HirExprKind::LayoutQuery(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::StringLiteral(_)
            | HirExprKind::NullLiteral
            | HirExprKind::Local(_)
            | HirExprKind::Param(_)
            | HirExprKind::Global(_)
            | HirExprKind::Field(_)
            | HirExprKind::SafeField(_)
            | HirExprKind::Index(_)
            | HirExprKind::ScopedPath { .. }
            | HirExprKind::SelfExpr
            | HirExprKind::ArithBinary(_)
            | HirExprKind::CmpBinary(_)
            | HirExprKind::LogicBinary(_)
            | HirExprKind::BitBinary(_)
            | HirExprKind::RangeBinary(_)
            | HirExprKind::StringConcat { .. }
            | HirExprKind::Unary(_)
            | HirExprKind::NewArray(_)
            | HirExprKind::StructInit(_)
            | HirExprKind::ArrayInit(_)
            | HirExprKind::HeapArrayInit { .. }
            | HirExprKind::ArrayConcat { .. }
            | HirExprKind::ArrayRepeat { .. }
            | HirExprKind::TupleInit(_)
            | HirExprKind::TupleAccess { .. }
            | HirExprKind::Block(_)
            | HirExprKind::Ternary(_)
            | HirExprKind::Match(_)
            | HirExprKind::MatchType(_)
            | HirExprKind::NullCoalesce(_)
            | HirExprKind::Assign(_)
            | HirExprKind::Compound(_)
            | HirExprKind::IncDec(_)
            | HirExprKind::Deref(_)
            | HirExprKind::ArrayLen(_)
            | HirExprKind::AddrOf(_)
            | HirExprKind::RefcountInc { .. }
            | HirExprKind::RefcountDec { .. }
            | HirExprKind::ShareOwned(_)
            | HirExprKind::TryUnwrapShared(_)
            | HirExprKind::Downgrade(_)
            | HirExprKind::UpgradeWeak(_)
            | HirExprKind::WeakDec(_)
            | HirExprKind::Cast(_)
            | HirExprKind::TypeCheck(_)
            | HirExprKind::Await(_)
            | HirExprKind::HandleIsDone(_)
            | HirExprKind::HandleIsAlive(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_)
            | HirExprKind::FnValue(_)
            // A `Closure` literal copies its scalar captures into a fresh
            // environment rather than adopting a source local's storage;
            // `EnvCapture` reads the env in a hoisted body. Neither moves a
            // source local out of this scope.
            | HirExprKind::Closure(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Error => {}
        }
    }
}
