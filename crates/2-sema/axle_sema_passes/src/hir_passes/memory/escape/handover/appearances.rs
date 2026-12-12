//! The positional half of the hand-over question: where a binding appears in a
//! block, and whether a launch is the last thing to name it.
//!
//! [`last_use`](super::last_use) states the rules; this file answers them over
//! one block's statements by counting appearances and asking whether each only
//! borrows what it names.
//!
//! Entry: the body as lowered. Exit: booleans and counts only, nothing written.

use axle_hir_core::ids::{LocalId, ParamId};

use axle_hir::expr::{CaptureSource, HirCallTarget, HirExpr, HirExprKind, HirLValue};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, walk_hir_lvalue, walk_hir_stmt, HirVisit};

use axle_sema_facts::ownership::retention::OwnershipFacts;

use super::binding::{Binding, BlockScope};

/// `true` when the launch at statement `k` of `block` is the last use of
/// `binding`: a local by the positional rules above, a parameter by having no
/// other appearance at all ([`FunctionFacts::owned_params`]) outside a loop.
pub(super) fn last_use_at(
    block: &HirBlock,
    k: usize,
    binding: Binding,
    scope: BlockScope,
    ownership: &OwnershipFacts,
) -> bool {
    match binding {
        Binding::Local(local) => local_last_use_at(block, k, local, ownership),
        Binding::Param(_) => scope == BlockScope::Once,
    }
}

/// `true` when statement `k` of `block` is the last statement naming `local`,
/// names it once, and every appearance since its declaration in this block
/// only borrows it.
fn local_last_use_at(
    block: &HirBlock,
    k: usize,
    local: LocalId,
    ownership: &OwnershipFacts,
) -> bool {
    let binding = Binding::Local(local);
    let earlier = block.stmts.get(..k).unwrap_or_default();
    let Some(decl) = earlier.iter().position(|s| declares(s, local)) else {
        return false;
    };
    let Some(launch) = block.stmts.get(k) else {
        return false;
    };
    if appearances(launch, binding) != 1 {
        return false;
    }
    let later = block.stmts.get(k + 1..).unwrap_or_default();
    if later.iter().any(|s| appearances(s, binding) > 0) {
        return false;
    }
    if block
        .result
        .as_deref()
        .is_some_and(|tail| expr_appearances(tail, binding) > 0)
    {
        return false;
    }
    let between = block.stmts.get(decl + 1..k).unwrap_or_default();
    between.iter().all(|s| only_borrows(s, local, ownership))
}

/// [`local_last_use_at`], and no statement between the declaration and the
/// launch names `local` at all.
///
/// A projection of the object may be bound under another name on the way
/// (`let k = j.ds`) and read after the launch, which the task's release of the
/// whole object would have freed under it. Borrowing the object for one
/// expression is not enough here, as it is for a named argument.
pub(super) fn sole_appearance_at(
    block: &HirBlock,
    k: usize,
    local: LocalId,
    ownership: &OwnershipFacts,
) -> bool {
    let earlier = block.stmts.get(..k).unwrap_or_default();
    let Some(decl) = earlier.iter().position(|s| declares(s, local)) else {
        return false;
    };
    let between = block.stmts.get(decl + 1..k).unwrap_or_default();
    let untouched = between
        .iter()
        .all(|s| appearances(s, Binding::Local(local)) == 0);
    untouched && local_last_use_at(block, k, local, ownership)
}

fn declares(stmt: &HirStmt, local: LocalId) -> bool {
    matches!(&stmt.kind, HirStmtKind::VariableDecl(d) if d.local == local)
}

/// How many times `stmt` names `binding`, as a value, a write target or a
/// closure capture.
fn appearances(stmt: &HirStmt, binding: Binding) -> usize {
    let mut count = Count { binding, seen: 0 };
    count.visit_stmt(stmt);
    count.seen
}

/// How many times `body` names the parameter `param`, in any block.
pub(super) fn param_appearances(body: &HirBlock, param: ParamId) -> usize {
    let mut count = Count {
        binding: Binding::Param(param),
        seen: 0,
    };
    count.visit_block(body);
    count.seen
}

fn expr_appearances(expr: &HirExpr, binding: Binding) -> usize {
    let mut count = Count { binding, seen: 0 };
    count.visit_expr(expr);
    count.seen
}

struct Count {
    binding: Binding,
    seen: usize,
}

impl HirVisit for Count {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if self.binding.is_read_by(expr) {
            self.seen += 1;
        }
        walk_hir_expr(self, expr);
    }

    fn visit_lvalue(&mut self, lvalue: &HirLValue) {
        if self.binding.is_written_by(lvalue) {
            self.seen += 1;
        }
        walk_hir_lvalue(self, lvalue);
    }

    fn visit_capture_source(&mut self, source: &CaptureSource) {
        if self.binding.is_captured_from(source) {
            self.seen += 1;
        }
    }
}

/// `true` when every appearance of `local` in `stmt` ends with the expression
/// it sits in.
fn only_borrows(stmt: &HirStmt, local: LocalId, ownership: &OwnershipFacts) -> bool {
    let mut probe = Exposure {
        local,
        ownership,
        outliving: 0,
        exposed: false,
    };
    probe.visit_stmt(stmt);
    !probe.exposed
}

/// Looks for an appearance of one local whose effect may outlive its
/// statement.
struct Exposure<'a> {
    local: LocalId,
    ownership: &'a OwnershipFacts,
    /// Depth inside code that runs later than where it is written: a deferred
    /// body, a launch, a closure, an async block. Any appearance there counts.
    outliving: u32,
    exposed: bool,
}

impl Exposure<'_> {
    fn outlived(&mut self, walk: impl FnOnce(&mut Self)) {
        self.outliving += 1;
        walk(self);
        self.outliving -= 1;
    }
}

impl HirVisit for Exposure<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if matches!(stmt.kind, HirStmtKind::Defer(_)) {
            self.outlived(|v| walk_hir_stmt(v, stmt));
            return;
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if self.outliving > 0 {
            self.exposed |= expr.is_local(self.local);
            walk_hir_expr(self, expr);
            return;
        }
        match &expr.kind {
            HirExprKind::Local(id) if *id == self.local => self.exposed = true,
            HirExprKind::Index(i) if i.receiver.is_local(self.local) => self.visit_expr(&i.idx),
            HirExprKind::ArrayLen(l) if l.receiver.is_local(self.local) => {}
            HirExprKind::Field(f) | HirExprKind::SafeField(f)
                if f.receiver.is_local(self.local) => {}
            HirExprKind::Call(call) => {
                if let HirCallTarget::Indirect(callee) = &call.target {
                    self.visit_expr(callee);
                }
                for (i, arg) in call.args.iter().enumerate() {
                    let borrowed = arg.is_local(self.local)
                        && !self.ownership.retains_arg_async(&call.target, i);
                    if !borrowed {
                        self.visit_expr(arg);
                    }
                }
            }
            HirExprKind::Spawn(_)
            | HirExprKind::Closure(_)
            | HirExprKind::AsyncBlock(_)
            | HirExprKind::Lambda(_) => self.outlived(|v| walk_hir_expr(v, expr)),
            // Another local's read, or a projection of one, and every form that
            // runs its operands now: what matters is in the operands.
            HirExprKind::Local(_)
            | HirExprKind::Index(_)
            | HirExprKind::ArrayLen(_)
            | HirExprKind::Field(_)
            | HirExprKind::SafeField(_)
            | HirExprKind::IntLiteral(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::StringLiteral(_)
            | HirExprKind::NullLiteral
            | HirExprKind::Param(_)
            | HirExprKind::Global(_)
            | HirExprKind::ScopedPath { .. }
            | HirExprKind::EnumCtor { .. }
            | HirExprKind::SelfExpr
            | HirExprKind::ArithBinary(_)
            | HirExprKind::CmpBinary(_)
            | HirExprKind::LogicBinary(_)
            | HirExprKind::BitBinary(_)
            | HirExprKind::RangeBinary(_)
            | HirExprKind::StringConcat { .. }
            | HirExprKind::Unary(_)
            | HirExprKind::Assign(_)
            | HirExprKind::Compound(_)
            | HirExprKind::IncDec(_)
            | HirExprKind::Cast(_)
            | HirExprKind::TypeCheck(_)
            | HirExprKind::Block(_)
            | HirExprKind::Ternary(_)
            | HirExprKind::Match(_)
            | HirExprKind::NullCoalesce(_)
            | HirExprKind::MatchType(_)
            | HirExprKind::StructInit(_)
            | HirExprKind::ArrayInit(_)
            | HirExprKind::TupleInit(_)
            | HirExprKind::TupleAccess { .. }
            | HirExprKind::HeapArrayInit { .. }
            | HirExprKind::ArrayConcat { .. }
            | HirExprKind::ArrayRepeat { .. }
            | HirExprKind::NewArray(_)
            | HirExprKind::HeapAlloc(_)
            | HirExprKind::StackAlloc(_)
            | HirExprKind::ArenaAlloc(_)
            | HirExprKind::SharedAlloc(_)
            | HirExprKind::ShareOwned(_)
            | HirExprKind::RefcountInc { .. }
            | HirExprKind::RefcountDec { .. }
            | HirExprKind::TryUnwrapShared(_)
            | HirExprKind::Downgrade(_)
            | HirExprKind::UpgradeWeak(_)
            | HirExprKind::WeakDec(_)
            | HirExprKind::Deref(_)
            | HirExprKind::AddrOf(_)
            | HirExprKind::Prefetch(_)
            | HirExprKind::LayoutQuery(_)
            | HirExprKind::Await(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::HandleIsDone(_)
            | HirExprKind::HandleIsAlive(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_)
            | HirExprKind::FnValue(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Error => walk_hir_expr(self, expr),
        }
    }

    fn visit_lvalue(&mut self, lvalue: &HirLValue) {
        match lvalue {
            HirLValue::Local(id) if *id == self.local => self.exposed = true,
            HirLValue::Index { receiver, idx, .. } if receiver.is_local(self.local) => {
                self.visit_expr(idx);
            }
            HirLValue::Field { receiver, .. } if receiver.is_local(self.local) => {}
            HirLValue::Local(_)
            | HirLValue::Param(_)
            | HirLValue::Field { .. }
            | HirLValue::Index { .. }
            | HirLValue::Deref(_)
            | HirLValue::Error => walk_hir_lvalue(self, lvalue),
        }
    }

    fn visit_capture_source(&mut self, source: &CaptureSource) {
        if matches!(source, CaptureSource::Local(id) if *id == self.local) {
            self.exposed = true;
        }
    }
}
