//! The body walks behind [`super::read_only`]: how a function is reached, and what
//! a body does with the struct parameters it is asked about.
//!
//! Every walk is read-only over the program and answers with owned data, so the
//! verdicts are taken before any stamp is written.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::{FunctionId, ParamId};

use axle_hir::expr::{CaptureSource, HirExpr, HirExprKind, HirLValue};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, walk_hir_lvalue, walk_hir_stmt, HirVisit};
use axle_sema_decisions::Blocker;

use axle_sema_facts::ownership::param::capture;

/// The functions named as values (`FnValue`) in any body.
pub(super) struct FunctionValues {
    named: HashSet<FunctionId>,
}

impl FunctionValues {
    /// Every function some body names as a value, lambdas' bodies included.
    pub(super) fn in_program(program: &HirProgram) -> HashSet<FunctionId> {
        let mut scan = FunctionValues {
            named: HashSet::new(),
        };

        for f in &program.functions {
            scan.visit_block(&f.body);
        }

        for l in &program.lambdas {
            scan.visit_lambda(l);
        }
        scan.named
    }
}

impl HirVisit for FunctionValues {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::FnValue(id) = &expr.kind {
            self.named.insert(*id);
        }
        walk_hir_expr(self, expr);
    }
}

/// Whether a body calls the function it belongs to, directly.
pub(super) struct SelfCalls<'a> {
    program: &'a HirProgram,
    own: FunctionId,
    found: bool,
}

impl<'a> SelfCalls<'a> {
    /// Whether `f`'s body holds a call that resolves to `f`.
    pub(super) fn found_in(program: &'a HirProgram, f: &HirFunction) -> bool {
        let mut scan = SelfCalls {
            program,
            own: f.id,
            found: false,
        };
        scan.visit_block(&f.body);
        scan.found
    }
}

impl HirVisit for SelfCalls<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Call(call) = &expr.kind {
            if self.program.resolve_call_fid(&call.target) == Some(self.own) {
                self.found = true;
            }
        }
        walk_hir_expr(self, expr);
    }
}

/// What a body does with a parameter that a private copy cannot honour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Offence {
    /// A field, an element or the whole value is stored to.
    Written,
    /// The address of the struct, or of a part of it, is taken.
    AddressTaken,
    /// A closure captures the struct.
    Captured,
}

impl Offence {
    /// The premise the journal files the refusal under.
    pub(super) fn blocker(self) -> Blocker {
        match self {
            Offence::Written => Blocker::ParameterWrittenInBody,
            Offence::AddressTaken => Blocker::ParameterAddressTaken,
            Offence::Captured => Blocker::ParameterCapturedByClosure,
        }
    }

    /// What the body does, in the journal's words.
    pub(super) fn why(self) -> &'static str {
        match self {
            Offence::Written => "the body writes the struct or a part of it",
            Offence::AddressTaken => "the body takes the address of the struct or of a part of it",
            Offence::Captured => "a closure captures the struct",
        }
    }
}

/// One body walk collecting, per watched parameter, the first use a private copy
/// cannot honour.
///
/// Writes reach a parameter through an lvalue, an array statement, an address or
/// a capture, and each of those has a hook here that names its variants without a
/// wildcard, so a new write-bearing shape must be classified before this builds.
/// Whole-value reads and field reads are not offences: they load from the copy.
///
/// A write through a pointer held in a field (`p.node.count = 1`) roots at the
/// parameter like a write to the struct itself and is refused with it: the walk
/// does not tell the two apart.
pub(super) struct Offences<'a> {
    watched: &'a HashSet<ParamId>,
    found: HashMap<ParamId, Offence>,
}

impl Offences<'_> {
    /// The first offence of each watched parameter in `body`; a parameter absent
    /// from the answer is only read.
    pub(super) fn scan(
        body: &HirBlock,
        watched: impl IntoIterator<Item = ParamId>,
    ) -> HashMap<ParamId, Offence> {
        let watched: HashSet<ParamId> = watched.into_iter().collect();
        let mut walk = Offences {
            watched: &watched,
            found: HashMap::new(),
        };
        walk.visit_block(body);
        walk.found
    }

    fn flag(&mut self, id: ParamId, offence: Offence) {
        if self.watched.contains(&id) {
            self.found.entry(id).or_insert(offence);
        }
    }

    /// Flag the parameter a place expression is rooted at, if it is watched.
    fn flag_root(&mut self, place: &HirExpr, offence: Offence) {
        if let Some(root) = capture::place_root(place, None) {
            self.flag(ParamId::new(root), offence);
        }
    }
}

impl HirVisit for Offences<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::AddrOf(place) = &expr.kind {
            self.flag_root(place, Offence::AddressTaken);
        }
        walk_hir_expr(self, expr);
    }

    fn visit_lvalue(&mut self, lvalue: &HirLValue) {
        match lvalue {
            HirLValue::Param(id) => self.flag(*id, Offence::Written),
            HirLValue::Field { receiver, .. } | HirLValue::Index { receiver, .. } => {
                self.flag_root(receiver, Offence::Written);
            }
            HirLValue::Deref(inner) => self.flag_root(inner, Offence::Written),
            HirLValue::Local(_) | HirLValue::Error => {}
        }
        walk_hir_lvalue(self, lvalue);
    }

    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match &stmt.kind {
            HirStmtKind::ArrayFill(fill) => self.flag_root(&fill.dst, Offence::Written),
            HirStmtKind::ArrayCopy(copy) => self.flag_root(&copy.dst, Offence::Written),
            HirStmtKind::ArrayMove(shift) => self.flag_root(&shift.dst, Offence::Written),
            HirStmtKind::VariableDecl(_)
            | HirStmtKind::Expression(_)
            | HirStmtKind::Return(_)
            | HirStmtKind::If(_)
            | HirStmtKind::While(_)
            | HirStmtKind::DoWhile(_)
            | HirStmtKind::ForLoop(_)
            | HirStmtKind::ForOf(_)
            | HirStmtKind::Break
            | HirStmtKind::Continue
            | HirStmtKind::Throw(_)
            | HirStmtKind::TryCatch(_)
            | HirStmtKind::Synchronized(_)
            | HirStmtKind::Defer(_)
            | HirStmtKind::Free(_)
            | HirStmtKind::FreeArray { .. }
            | HirStmtKind::ReclaimSlot { .. }
            | HirStmtKind::StringFree(_)
            | HirStmtKind::MutexDestroy(_)
            | HirStmtKind::CloseStdlibHandle { .. }
            | HirStmtKind::CancelFutureHandle { .. }
            | HirStmtKind::StackDtor { .. }
            | HirStmtKind::DropOwnedObject { .. }
            | HirStmtKind::DropTraitObject { .. }
            | HirStmtKind::DropArray { .. }
            | HirStmtKind::DropEnumPayload { .. }
            | HirStmtKind::DropClosureEnv { .. }
            | HirStmtKind::SuperCall(_)
            | HirStmtKind::Block(_)
            | HirStmtKind::NestedItem(_)
            | HirStmtKind::Error => {}
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_capture_source(&mut self, source: &CaptureSource) {
        match source {
            CaptureSource::Param(id) => self.flag(*id, Offence::Captured),
            CaptureSource::Local(_) | CaptureSource::SelfRecv => {}
        }
    }
}
