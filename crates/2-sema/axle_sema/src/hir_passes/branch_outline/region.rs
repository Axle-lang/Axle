//! Which part of a body leaves it, and whether it may.
//!
//! A region is a run of top-level statements of the body: the **tail** after a
//! guard that returns (`if (c) { return; }` then the rest, in a function
//! returning nothing), or the **block of an `if`** statement. Either one ends
//! with its block's parked `result`, which is the last statement written and
//! whose value nothing reads. It leaves only when it is
//! worth a call and when nothing in it depends on being where it is:
//!
//! - no statement leaves the region early or unwinds from it — `return`,
//!   `throw`, `defer`, a `try`, a monitor, a `super` call, a nested item —
//!   and no call in it may throw, so the caller needs no poll after the new
//!   call;
//! - no expression captures the frame — a lambda, a closure, an environment
//!   read, an async construct — or binds a name the scan cannot see declared —
//!   a `match` pattern;
//! - every local it reads but does not declare is a value that owns nothing,
//!   passed by value, and none is written or has its address taken; a
//!   parameter it reads is a borrow (shared or mutable) or owns nothing, and
//!   none is written; a `self` it reads is a pointer receiver;
//! - a cleanup statement names only a local the region declares.
//!
//! Worth a call means it allocates. An allocation marks the path taken when
//! the fast one did not fit — a growth, a first use — and costs more than the
//! call on every run. A loop alone does not: it is as often the function's
//! whole work, and a loop moved out of its function loses every fact the
//! caller had established about its values, which is what its bounds checks
//! were elided on.
//!
//! Every refusal runs one way: the body stays as written, which costs the fold
//! and never a behaviour. The two classifiers below are exhaustive, so a new
//! statement or expression kind is refused until someone decides otherwise.

use std::collections::{BTreeSet, HashSet};

use axle_common::OwnershipKind;
use axle_hir::visitor::{walk_hir_expr, walk_hir_lvalue, walk_hir_stmt, HirVisit};
use axle_hir::{
    ExprWrite, HirBlock, HirCallTarget, HirElse, HirExpr, HirExprKind, HirForPattern, HirFunction,
    HirLValue, HirProgram, HirStmt, HirStmtKind, HirType, LocalId, ParamId, SelfAbiKind,
};
use axle_hir_facts::place::root::{root_binding_of_lvalue, RootBinding};

/// Where the region sits in the body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RegionAt {
    /// Top-level statements `start..` — the rest of the body after a guard
    /// that returns.
    Tail { start: usize },
    /// The `then` block of the `if` at top-level statement `stmt`.
    Then { stmt: usize },
    /// The terminal `else` block of the `if` at top-level statement `stmt`.
    Else { stmt: usize },
}

/// What the region reads from outside itself, in the order the new function
/// takes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum Capture {
    /// The caller's receiver.
    SelfValue,
    /// A caller parameter.
    Param(ParamId),
    /// A caller local declared before the region.
    Local(LocalId),
}

/// An admitted region.
#[derive(Debug)]
pub(super) struct Region {
    pub(super) at: RegionAt,
    pub(super) captures: Vec<Capture>,
    /// The locals the region declares, which move with it.
    pub(super) declared: HashSet<LocalId>,
}

/// The first region of `f` that may leave it, or `None`.
pub(super) fn find(program: &HirProgram, f: &HirFunction) -> Option<Region> {
    let stmts = &f.body.stmts;
    for (i, stmt) in stmts.iter().enumerate() {
        let HirStmtKind::If(branch) = &stmt.kind else {
            continue;
        };
        let rest = &stmts[i + 1..];
        let has_rest = !rest.is_empty() || f.body.result.is_some();
        if f.return_type == HirType::Unit && returns_at_once(&branch.then_block) && has_rest {
            let tail = RegionAt::Tail { start: i + 1 };
            if let Some(region) = admit(program, f, rest, f.body.result.as_deref(), tail) {
                return Some(region);
            }
        }
        if let Some(region) =
            admit_block(program, f, &branch.then_block, RegionAt::Then { stmt: i })
        {
            return Some(region);
        }
        if let Some(HirElse::Block(block)) = &branch.else_arm {
            if let Some(region) = admit_block(program, f, block, RegionAt::Else { stmt: i }) {
                return Some(region);
            }
        }
    }
    None
}

/// `{ return; }`, possibly after statements that only clean up — the guard
/// whose other side is the tail.
fn returns_at_once(block: &HirBlock) -> bool {
    block.result.is_none()
        && matches!(block.stmts.last(), Some(s) if matches!(s.kind, HirStmtKind::Return(None)))
}

fn admit_block(
    program: &HirProgram,
    f: &HirFunction,
    block: &HirBlock,
    at: RegionAt,
) -> Option<Region> {
    admit(program, f, &block.stmts, block.result.as_deref(), at)
}

/// `stmts` then `result` as a region of `f`, when every condition in the
/// module doc holds.
fn admit(
    program: &HirProgram,
    f: &HirFunction,
    stmts: &[HirStmt],
    result: Option<&HirExpr>,
    at: RegionAt,
) -> Option<Region> {
    let mut scan = Scan {
        program,
        receiver: f.receiver_param(),
        refused: false,
        heavy: false,
        declared: HashSet::new(),
        read_locals: BTreeSet::new(),
        written_locals: HashSet::new(),
        read_params: BTreeSet::new(),
        reads_self: false,
        direct_locals: HashSet::new(),
    };
    for stmt in stmts {
        scan.visit_stmt(stmt);
    }
    if let Some(result) = result {
        scan.visit_expr(result);
    }
    if scan.refused || !scan.heavy {
        return None;
    }
    let outer: Vec<LocalId> = scan
        .read_locals
        .iter()
        .copied()
        .filter(|l| !scan.declared.contains(l))
        .collect();
    let admitted_locals = outer.iter().all(|l| {
        !scan.written_locals.contains(l)
            && f.locals
                .iter()
                .find(|local| local.id == *l)
                .is_some_and(|local| owns_nothing(program, &local.ty))
    });
    let admitted_params = scan.read_params.iter().all(|p| {
        f.params
            .iter()
            .find(|param| param.id == *p)
            .is_some_and(|param| {
                param.ownership != OwnershipKind::Owned || owns_nothing(program, &param.ty)
            })
    });
    let admitted_self = !scan.reads_self || f.self_abi == SelfAbiKind::Pointer;
    let cleanups_inner = scan.direct_locals.iter().all(|l| scan.declared.contains(l));
    if !(admitted_locals && admitted_params && admitted_self && cleanups_inner) {
        return None;
    }
    let mut captures: Vec<Capture> = Vec::new();
    if scan.reads_self {
        captures.push(Capture::SelfValue);
    }
    captures.extend(scan.read_params.iter().map(|p| Capture::Param(*p)));
    captures.extend(outer.into_iter().map(Capture::Local));
    Some(Region {
        at,
        captures,
        declared: scan.declared,
    })
}

/// A value that has no teardown: copying it into a parameter duplicates
/// nothing anyone must release.
fn owns_nothing(program: &HirProgram, ty: &HirType) -> bool {
    ty.is_value_primitive() || program.is_inert_value_ty(ty)
}

struct Scan<'p> {
    program: &'p HirProgram,
    /// The caller's receiver parameter, read as the receiver however it is
    /// spelled.
    receiver: Option<ParamId>,
    refused: bool,
    heavy: bool,
    declared: HashSet<LocalId>,
    read_locals: BTreeSet<LocalId>,
    written_locals: HashSet<LocalId>,
    read_params: BTreeSet<ParamId>,
    reads_self: bool,
    /// Locals a cleanup statement names directly rather than through an
    /// expression.
    direct_locals: HashSet<LocalId>,
}

impl Scan<'_> {
    /// Whether a call through `target` may throw — a callee this pass cannot
    /// resolve may.
    fn may_throw(&self, target: &HirCallTarget) -> bool {
        match target {
            HirCallTarget::Builtin(_) | HirCallTarget::VectorBuiltin { .. } => false,
            HirCallTarget::Function(_) | HirCallTarget::Method { .. } => self
                .program
                .resolve_call_fid(target)
                .and_then(|fid| self.program.try_function(fid))
                .is_none_or(|callee| callee.may_throw),
            HirCallTarget::TraitMethod { .. }
            | HirCallTarget::Constructor(_)
            | HirCallTarget::Indirect(_)
            | HirCallTarget::Import(_) => true,
        }
    }
}

impl HirVisit for Scan<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match &stmt.kind {
            HirStmtKind::VariableDecl(decl) => {
                self.declared.insert(decl.local);
            }
            HirStmtKind::ForOf(for_of) => match &for_of.pattern {
                HirForPattern::Identifier(local) => {
                    self.declared.insert(*local);
                }
                HirForPattern::Destructure(locals) => self.declared.extend(locals.iter().copied()),
            },
            HirStmtKind::DropEnumPayload { local, .. } => {
                self.direct_locals.insert(*local);
            }
            HirStmtKind::DropClosureEnv { env_local, .. } => {
                self.direct_locals.insert(*env_local);
            }
            // A statement that leaves the region, unwinds from it, or names
            // something the new function would not have.
            HirStmtKind::Return(_)
            | HirStmtKind::Throw(_)
            | HirStmtKind::TryCatch(_)
            | HirStmtKind::TryResources(_)
            | HirStmtKind::Synchronized(_)
            | HirStmtKind::Defer(_)
            | HirStmtKind::SuperCall(_)
            | HirStmtKind::NestedItem(_)
            | HirStmtKind::Error => self.refused = true,
            // A `break` / `continue` in a top-level region targets a loop the
            // region holds: the body's top level is inside none.
            HirStmtKind::Expression(_)
            | HirStmtKind::If(_)
            | HirStmtKind::While(_)
            | HirStmtKind::DoWhile(_)
            | HirStmtKind::ForLoop(_)
            | HirStmtKind::Break
            | HirStmtKind::Continue
            | HirStmtKind::Free(_)
            | HirStmtKind::FreeArray { .. }
            | HirStmtKind::ReclaimSlot { .. }
            | HirStmtKind::StringFree(_)
            | HirStmtKind::MutexDestroy(_)
            | HirStmtKind::CloseStdlibHandle { .. }
            | HirStmtKind::StackDtor { .. }
            | HirStmtKind::DropOwnedObject { .. }
            | HirStmtKind::DropArray { .. }
            | HirStmtKind::Block(_)
            | HirStmtKind::ArrayFill(_)
            | HirStmtKind::ArrayCopy(_)
            | HirStmtKind::ArrayMove(_) => {}
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        match expr.kind.write() {
            // A store into a field or an element of a binding writes that
            // binding: an outer value is handed to the new function by value,
            // so a write through it would land in the copy.
            Some(ExprWrite::Place(lvalue)) => match root_binding_of_lvalue(lvalue) {
                Some(RootBinding::Local(local)) => {
                    self.written_locals.insert(LocalId::new(local));
                }
                Some(RootBinding::Param(_)) => self.refused = true,
                None => {}
            },
            Some(ExprWrite::AddrOf(inner)) => {
                if matches!(
                    inner.kind,
                    HirExprKind::Local(_) | HirExprKind::Param(_) | HirExprKind::SelfExpr
                ) {
                    self.refused = true;
                }
            }
            None => {}
        }
        match &expr.kind {
            HirExprKind::Local(local) => {
                self.read_locals.insert(*local);
            }
            HirExprKind::Param(param) if Some(*param) == self.receiver => self.reads_self = true,
            HirExprKind::Param(param) => {
                self.read_params.insert(*param);
            }
            HirExprKind::SelfExpr => self.reads_self = true,
            HirExprKind::Call(call) => {
                if self.may_throw(&call.target) {
                    self.refused = true;
                }
            }
            HirExprKind::StackAlloc(a)
            | HirExprKind::HeapAlloc(a)
            | HirExprKind::SharedAlloc(a) => {
                self.heavy = true;
                if a.ctor.emits_call() {
                    self.refused = true;
                }
            }
            HirExprKind::MallocArray(_)
            | HirExprKind::ArrayInit(_)
            | HirExprKind::HeapArrayInit { .. }
            | HirExprKind::ArrayRepeat { .. }
            | HirExprKind::ArrayConcat { .. } => self.heavy = true,
            // Captures the frame, suspends, or binds through a pattern.
            HirExprKind::ArenaAlloc(_)
            | HirExprKind::Match(_)
            | HirExprKind::MatchType(_)
            | HirExprKind::Spawn(_)
            | HirExprKind::AsyncBlock(_)
            | HirExprKind::Await(_)
            | HirExprKind::TaskIsAlive(_)
            | HirExprKind::FutureIsDone(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_)
            | HirExprKind::Lambda(_)
            | HirExprKind::Closure(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Error => self.refused = true,
            HirExprKind::IntLiteral(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::StringLiteral(_)
            | HirExprKind::NullLiteral
            | HirExprKind::Global(_)
            | HirExprKind::Field(_)
            | HirExprKind::SafeField(_)
            | HirExprKind::Index(_)
            | HirExprKind::ArrayLen(_)
            | HirExprKind::ScopedPath { .. }
            | HirExprKind::EnumCtor { .. }
            | HirExprKind::ArithBinary(_)
            | HirExprKind::CmpBinary(_)
            | HirExprKind::LogicBinary(_)
            | HirExprKind::BitBinary(_)
            | HirExprKind::RangeBinary(_)
            | HirExprKind::StringConcat { .. }
            | HirExprKind::Unary(_)
            | HirExprKind::StructInit(_)
            | HirExprKind::TupleInit(_)
            | HirExprKind::TupleAccess { .. }
            | HirExprKind::Block(_)
            | HirExprKind::Ternary(_)
            | HirExprKind::NullCoalesce(_)
            | HirExprKind::Assign(_)
            | HirExprKind::Compound(_)
            | HirExprKind::IncDec(_)
            | HirExprKind::Deref(_)
            | HirExprKind::AddrOf(_)
            | HirExprKind::RefcountInc { .. }
            | HirExprKind::RefcountDec { .. }
            | HirExprKind::ShareOwned(_)
            | HirExprKind::TryUnwrapShared(_)
            | HirExprKind::Downgrade(_)
            | HirExprKind::UpgradeWeak(_)
            | HirExprKind::WeakDec(_)
            | HirExprKind::LayoutQuery(_)
            | HirExprKind::Cast(_)
            | HirExprKind::TypeCheck(_)
            | HirExprKind::FnValue(_)
            | HirExprKind::Prefetch(_) => {}
        }
        walk_hir_expr(self, expr);
    }

    fn visit_lvalue(&mut self, lvalue: &HirLValue) {
        if let HirLValue::Local(local) = lvalue {
            self.read_locals.insert(*local);
        }
        walk_hir_lvalue(self, lvalue);
    }
}
