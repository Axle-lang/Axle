//! Which `string` locals of a function are accumulators: every value they ever
//! hold is a buffer of their own.
//!
//! `s = s + x` mints a fresh buffer and displaces the one `s` held. The local
//! qualifies when it is declared from a literal or an owning producer, written
//! only by statement-level stores of one, and read only where the bytes are
//! copied — a concat operand, a comparison operand, an argument a callee only
//! reads — or handed out whole by a `return`. A literal is tagged static, so a
//! release of it is a no-op, which is what lets a literal count as owning.
//!
//! A `string | null` local qualifies by the same rule, `null` counting as a
//! buffer of its own for the same reason: the string door skips a null, so
//! releasing one releases nothing. This is what owes the copy a handler stores
//! into a nullable declared outside its `try`, and what releases the value a
//! later store displaces.
//!
//! Two readers ask the one predicate. `drop_insertion::reclaim::string_reclaim` releases
//! the value each store supersedes and the final one at scope exit;
//! `returns_owned_string` counts a returned accumulator as an owning producer,
//! so the caller releases the value the function hands back. The two must
//! agree, or a value one side believes owned is one the other frees.
//!
//! Which way it errs: a read anywhere else, a write in any other form, a
//! capture, a launch, or a lambda anywhere in the body, and no
//! local of the function qualifies — the leak it always had, never a release
//! of a buffer something else reads.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::LocalId;

use axle_hir::expr::{CaptureSource, HirCallTarget, HirExpr, HirExprKind, HirLValue};
use axle_hir::program::HirFunction;
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};

use axle_sema_facts::ownership::retention::OwnershipFacts;

/// What the scan asks of a callee.
pub(crate) trait StringCallees {
    /// `true` when a call through `target` hands back a fresh owned `string`.
    fn mints(&self, target: &HirCallTarget) -> bool;

    /// `true` when argument `index` of a call through `target` is only read.
    fn only_reads(&self, target: &HirCallTarget, index: usize) -> bool;

    /// `true` when `value` is the fresh `string` of a call. A machine waits for
    /// the call it makes, and the text it lands is the one the callee returned.
    fn hands_over_a_string(&self, value: &HirExpr) -> bool {
        match &value.kind {
            HirExprKind::Call(call) => self.mints(&call.target),
            HirExprKind::Await(wait) => {
                matches!(&wait.future.kind, HirExprKind::Call(call) if self.mints(&call.target))
            }
            _ => false,
        }
    }
}

/// `true` when argument `index` of a call through `target` is only read: a
/// builtin whose row keeps nothing, or a bodiless callee whose parameter is
/// not `own` — the signature-level trust the scope-exit string free already
/// places in a shim. A callee with a body is not trusted: a body may hand its
/// parameter back.
pub(crate) fn call_only_reads(
    ownership: &OwnershipFacts,
    native_fns: &HashSet<u32>,
    target: &HirCallTarget,
    index: usize,
) -> bool {
    if matches!(target, HirCallTarget::Builtin(_)) {
        return !ownership.retains_arg(target, index);
    }
    ownership
        .resolve(target)
        .is_some_and(|fid| native_fns.contains(&fid))
        && !ownership.retains_arg_or_frames_it(target, index)
}

/// The accumulators of `f`.
pub(crate) fn accumulator_locals(f: &HirFunction, callees: &dyn StringCallees) -> HashSet<LocalId> {
    if f.carried_body {
        return HashSet::new();
    }
    let mut scan = Scan {
        callees,
        usage: HashMap::new(),
        opaque: false,
    };
    // The body's tail is its implicit return; a nested block's tail is a
    // value handed to whatever holds the block, and stays a plain read.
    if let Some(HirExprKind::Local(local)) = f.body.result.as_deref().map(|r| &r.kind) {
        scan.usage_of(*local).returned_reads += 1;
    }
    scan.visit_block(&f.body);
    if scan.opaque {
        return HashSet::new();
    }
    scan.usage
        .into_iter()
        .filter(|(_, usage)| usage.is_accumulator())
        .map(|(local, _)| local)
        .collect()
}

/// How one local is declared, written and read.
#[derive(Debug, Default)]
struct Usage {
    /// `string` declarations naming it — one, or it is not a binding this
    /// scan understands.
    declarations: u32,
    /// The declaration's initialiser is a buffer of its own.
    declared_owning: bool,
    /// Statement-level stores of a buffer of its own.
    owning_stores: u32,
    /// Writes of any form.
    writes: u32,
    /// Reads of any form.
    reads: u32,
    /// Reads that copy the bytes.
    copied_reads: u32,
    /// Reads that hand the whole value out of the function.
    returned_reads: u32,
    /// Named by a closure capture.
    captured: bool,
}

impl Usage {
    fn is_accumulator(&self) -> bool {
        self.declarations == 1
            && self.declared_owning
            && self.owning_stores > 0
            && self.writes == self.owning_stores
            && self.reads == self.copied_reads + self.returned_reads
            && !self.captured
    }
}

struct Scan<'a> {
    callees: &'a dyn StringCallees,
    usage: HashMap<LocalId, Usage>,
    /// The body launches a task, or builds a lambda: a read
    /// inside one may outlive the frame, and none of them is followed here.
    opaque: bool,
}

impl Scan<'_> {
    fn usage_of(&mut self, local: LocalId) -> &mut Usage {
        self.usage.entry(local).or_default()
    }

    /// `true` when `value` is a buffer nothing else names: a literal (static,
    /// so its release is a no-op), a concatenation, a call proven to mint one,
    /// or a `null` (nothing to release). The lift into a `string | null` slot
    /// changes the slot's shape, not where the buffer came from, so it is
    /// looked through.
    fn produces_own_buffer(&self, value: &HirExpr) -> bool {
        match &value.peel_nullable_wrap().kind {
            HirExprKind::StringLiteral(_)
            | HirExprKind::StringConcat { .. }
            | HirExprKind::NullLiteral => true,
            _ => self.callees.hands_over_a_string(value.peel_nullable_wrap()),
        }
    }

    /// Count `expr` as a store when it writes a buffer of its own into a
    /// local.
    fn note_owning_store(&mut self, expr: &HirExpr) {
        let HirExprKind::Assign(assign) = &expr.kind else {
            return;
        };
        if let HirLValue::Local(local) = &assign.target {
            if self.produces_own_buffer(&assign.value) {
                self.usage_of(*local).owning_stores += 1;
            }
        }
    }

    /// Count `operand` as a copied read when it is a bare local.
    fn note_copied(&mut self, operand: &HirExpr) {
        if let HirExprKind::Local(local) = &operand.kind {
            self.usage_of(*local).copied_reads += 1;
        }
    }
}

impl HirVisit for Scan<'_> {
    fn visit_block(&mut self, block: &HirBlock) {
        // A store in a block's result position is moved into its statements by
        // the rewrite (`Walker::settle_tail_stores`), so it counts as one.
        if let Some(result) = block.result.as_deref() {
            self.note_owning_store(result);
        }
        walk_hir_block(self, block);
    }

    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            if decl.ty.carries_string() {
                let owning = decl
                    .init
                    .as_ref()
                    .is_some_and(|init| self.produces_own_buffer(init));
                let usage = self.usage_of(decl.local);
                usage.declarations += 1;
                usage.declared_owning = owning;
            }
        }
        if let HirStmtKind::Expression(expr) = &stmt.kind {
            self.note_owning_store(expr);
        }
        if let HirStmtKind::Return(Some(value)) = &stmt.kind {
            if let HirExprKind::Local(local) = &value.kind {
                self.usage_of(*local).returned_reads += 1;
            }
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if let Some(local) = expr.written_local() {
            self.usage_of(local).writes += 1;
        }
        if let HirExprKind::Local(local) = &expr.kind {
            self.usage_of(*local).reads += 1;
        }
        if let HirExprKind::StringConcat { parts } = &expr.kind {
            parts.iter().for_each(|part| self.note_copied(part));
        }
        if let HirExprKind::CmpBinary(cmp) = &expr.kind {
            self.note_copied(&cmp.lhs);
            self.note_copied(&cmp.rhs);
        }
        if let HirExprKind::Call(call) = &expr.kind {
            for (index, arg) in call.args.iter().enumerate() {
                if self.callees.only_reads(&call.target, index) {
                    self.note_copied(arg);
                }
            }
        }
        if matches!(expr.kind, HirExprKind::Spawn(_)) {
            self.opaque = true;
        }
        walk_hir_expr(self, expr);
    }

    fn visit_capture_source(&mut self, source: &CaptureSource) {
        if let CaptureSource::Local(local) = source {
            self.usage_of(*local).captured = true;
        }
    }
}
