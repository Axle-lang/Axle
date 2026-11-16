//! Which named arguments of a launch are the frame's last use of what they
//! name — the ones the frame can hand to the task.
//!
//! A frame that keeps reading a value after launching a task with it cannot
//! give it away: its own release, at scope exit, is the only one ordered after
//! its reads. A frame that never names the value again has nothing left to
//! order, and handing the release to the task is what lets the task outlive
//! the frame. So the question is positional, and it is asked of one block:
//!
//! - the launch is the whole of statement `k` — a `let`, an expression
//!   statement, a `return`, a store — of the block that declared the local, so
//!   it runs exactly once per declaration;
//! - statement `k` names the local once, as this argument;
//! - nothing after `k` in the block names it;
//! - between the declaration and `k`, every appearance only borrows it for the
//!   length of an expression: a projection, an element store, an argument a
//!   callee does not keep. A copy into another name, an earlier launch, a
//!   `defer`, a closure — anything whose effect outlives its statement — keeps
//!   it with the frame.
//!
//! Conservative towards leaking: every refusal leaves the release with the
//! frame, as before the launch existed. A path that leaves the block between
//! the declaration and the launch (an early `return`) releases nothing, since
//! the frame's release is withheld for the whole function — a leak on that
//! path, never a second release.
//!
//! An `own` parameter is asked a coarser question, because it is declared at
//! the function's entry and any statement of any block may name it: it is
//! handed over only when its one appearance in the whole body is this launch,
//! and the launch is not in a loop. The frame withholds an `own` parameter
//! handed to any launch whatever the answer, so a refusal here leaks, and an
//! acceptance makes the worker its one releaser.
//!
//! Entry: the body as lowered, before `drop_insertion`. Exit: argument
//! positions only.

use std::collections::{HashMap, HashSet};

use axle_hir::visitor::{walk_hir_expr, walk_hir_lvalue, walk_hir_stmt, HirVisit};
use axle_hir::{
    CaptureSource, HirBlock, HirCallTarget, HirExpr, HirExprKind, HirLValue, HirSpawn, HirStmt,
    HirStmtKind, HirType, LocalId, ParamId,
};

use axle_hir_facts::ownership::retention::OwnershipFacts;

use super::fate::FateTables;

/// What one function contributes to the question.
pub(super) struct FunctionFacts<'a> {
    pub(super) tables: &'a FateTables<'a>,
    /// Each local's declared type.
    pub(super) local_tys: HashMap<LocalId, HirType>,
    /// The locals declared from storage this frame obtained and never rebound.
    pub(super) obtained: HashSet<LocalId>,
    /// The `own` parameters whose only appearance in the body is a launch
    /// argument, with their declared types: the frame owns each from its entry
    /// and nothing else in the body can read it, write it or capture it.
    pub(super) owned_params: HashMap<ParamId, HirType>,
}

/// What a launch argument names: a local, or an `own` parameter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Binding {
    Local(LocalId),
    Param(ParamId),
}

impl Binding {
    /// The binding `expr` reads, when it reads one.
    fn read_by(expr: &HirExpr) -> Option<Self> {
        match expr.kind {
            HirExprKind::Local(local) => Some(Self::Local(local)),
            HirExprKind::Param(param) => Some(Self::Param(param)),
            _ => None,
        }
    }

    fn is_read_by(self, expr: &HirExpr) -> bool {
        Self::read_by(expr) == Some(self)
    }

    fn is_written_by(self, lvalue: &HirLValue) -> bool {
        match (self, lvalue) {
            (Self::Local(local), HirLValue::Local(written)) => local == *written,
            (Self::Param(param), HirLValue::Param(written)) => param == *written,
            (Self::Local(_) | Self::Param(_), _) => false,
        }
    }

    fn is_captured_from(self, source: &CaptureSource) -> bool {
        match (self, source) {
            (Self::Local(local), CaptureSource::Local(captured)) => local == *captured,
            (Self::Param(param), CaptureSource::Param(captured)) => param == *captured,
            (Self::Local(_) | Self::Param(_), _) => false,
        }
    }
}

/// Whether the block a launch sits in runs at most once per call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BlockScope {
    /// No enclosing loop: the launch runs once, or not at all.
    Once,
    /// Inside a loop or a deferred statement: the launch may run again.
    Repeating,
}

impl BlockScope {
    /// The scope of the blocks nested in `stmt`, itself in `self`.
    pub(super) fn within(self, stmt: &HirStmt) -> Self {
        match (self, &stmt.kind) {
            (Self::Repeating, _) => Self::Repeating,
            (
                Self::Once,
                HirStmtKind::While(_)
                | HirStmtKind::DoWhile(_)
                | HirStmtKind::ForLoop(_)
                | HirStmtKind::ForOf(_)
                | HirStmtKind::Defer(_),
            ) => Self::Repeating,
            (Self::Once, _) => Self::Once,
        }
    }
}

/// The launch statement `stmt` is wholly made of, when it is one.
pub(super) fn top_launch(stmt: &HirStmt) -> Option<&HirSpawn> {
    let expr = match &stmt.kind {
        HirStmtKind::VariableDecl(decl) => decl.init.as_ref()?,
        HirStmtKind::Expression(e) => match &e.kind {
            HirExprKind::Assign(a) => a.value.as_ref(),
            _ => e,
        },
        HirStmtKind::Return(Some(e)) => e,
        _ => return None,
    };
    match &expr.peel_casts().kind {
        HirExprKind::Spawn(spawn) => Some(spawn),
        _ => None,
    }
}

/// [`top_launch`], for the stamping walk.
pub(super) fn top_launch_mut(stmt: &mut HirStmt) -> Option<&mut HirSpawn> {
    // An assignment is peeled only as the statement itself, as `top_launch` does.
    let mut assign_peelable = matches!(stmt.kind, HirStmtKind::Expression(_));
    let mut expr = match &mut stmt.kind {
        HirStmtKind::VariableDecl(decl) => decl.init.as_mut()?,
        HirStmtKind::Expression(e) => e,
        HirStmtKind::Return(Some(e)) => e,
        _ => return None,
    };
    loop {
        expr = match &mut expr.kind {
            HirExprKind::Assign(a) if assign_peelable => {
                assign_peelable = false;
                a.value.as_mut()
            }
            HirExprKind::Cast(c) => {
                assign_peelable = false;
                c.expr.as_mut()
            }
            HirExprKind::Spawn(spawn) => return Some(spawn),
            _ => return None,
        };
    }
}

/// The argument positions of the launch at `block.stmts[k]` whose local this
/// frame hands to the task, per the rules in the module header.
pub(super) fn handed_positions(
    block: &HirBlock,
    k: usize,
    scope: BlockScope,
    cx: &FunctionFacts<'_>,
) -> Vec<usize> {
    let Some(stmt) = block.stmts.get(k) else {
        return Vec::new();
    };
    let Some(spawn) = top_launch(stmt) else {
        return Vec::new();
    };
    spawn
        .launch_args()
        .iter()
        .enumerate()
        .filter_map(|(index, arg)| Some((index, Binding::read_by(arg)?)))
        .filter(|&(index, binding)| {
            handable(cx, spawn, index, binding)
                && last_use_at(block, k, binding, scope, cx.tables.ownership)
        })
        .map(|(index, _)| index)
        .collect()
}

/// The facts about `binding` alone: this frame obtained it (or owns it as a
/// parameter), it has a release a worker can run, and the target does not keep
/// it.
///
/// A `string` local qualifies like any other: its frame release is the
/// owned-string analysis's, which runs after this pass and refuses its
/// scope-exit free to every `string` named as a launch argument
/// (`ffi_string_ownership::disqualify`), handed or not.
fn handable(cx: &FunctionFacts<'_>, spawn: &HirSpawn, index: usize, binding: Binding) -> bool {
    let ty = match binding {
        Binding::Local(local) if cx.obtained.contains(&local) => cx.local_tys.get(&local),
        Binding::Param(param) => cx.owned_params.get(&param),
        Binding::Local(_) => None,
    };
    let Some(ty) = ty else {
        return false;
    };
    if ty.is_strong_refcounted() {
        return false;
    }
    cx.tables.release_of(ty).is_some()
        && !cx.tables.callee_keeps(&spawn.call, index)
        && !cx.tables.result_may_borrow_arguments(&spawn.call)
}

/// `true` when the launch at statement `k` of `block` is the last use of
/// `binding`: a local by the positional rules above, a parameter by having no
/// other appearance at all ([`FunctionFacts::owned_params`]) outside a loop.
fn last_use_at(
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
            _ => walk_hir_expr(self, expr),
        }
    }

    fn visit_lvalue(&mut self, lvalue: &HirLValue) {
        match lvalue {
            HirLValue::Local(id) if *id == self.local => self.exposed = true,
            HirLValue::Index { receiver, idx, .. } if receiver.is_local(self.local) => {
                self.visit_expr(idx);
            }
            HirLValue::Field { receiver, .. } if receiver.is_local(self.local) => {}
            _ => walk_hir_lvalue(self, lvalue),
        }
    }

    fn visit_capture_source(&mut self, source: &CaptureSource) {
        if matches!(source, CaptureSource::Local(id) if *id == self.local) {
            self.exposed = true;
        }
    }
}
