//! The walk itself: one pass over a body, marking every parameter whose
//! pointer reaches a position that is not a pure load-through.
//!
//! Split from the entry points so the *enumeration* — which arms absorb a
//! receiver, which leak it, which relax under a [`CapturePolicy`] — reads as
//! one exhaustive list rather than as an appendix to the API.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::ParamId;

use axle_hir::expr::{CaptureSource, HirCallTarget, HirExpr, HirExprKind, HirLValue, HirSpawn};
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};

use super::{
    place_root, CaptureChannel, CapturePolicy, InteriorAddress, LentPlaceAddress, MatchOverParam,
    PassedArgument,
};

/// One body walk collecting the parameter ids whose reference escapes — the
/// sole copy of the capture / escape enumeration the two consumer passes read.
pub(super) struct ParamCaptureWalk<'a> {
    /// Every parameter whose reference escapes the frame.
    pub(super) captured: HashSet<ParamId>,
    /// The receiver parameter id (`self`) when this is a method /
    /// constructor, so a bare `SelfExpr` roots like `Param`.
    pub(super) self_id: Option<ParamId>,
    /// What this consumer has proved about the two relaxable positions.
    pub(super) policy: CapturePolicy<'a>,
    /// The route by which each captured parameter first escaped. Bookkeeping
    /// beside `captured`: it is written at the same sites and read by nothing
    /// that decides.
    pub(super) channels: HashMap<ParamId, CaptureChannel>,
    /// The enclosing position a bare parameter reaching the backstop arm is
    /// read in, so the arm can say how it leaked.
    pub(super) position: CaptureChannel,
}

impl ParamCaptureWalk<'_> {
    /// Mark `param` captured, remembering the first channel it left through.
    fn capture(&mut self, param: ParamId, channel: CaptureChannel) {
        self.captured.insert(param);
        self.channels.entry(param).or_insert(channel);
    }

    /// Visit `expr`'s children with `channel` as the position a bare parameter
    /// leaks in.
    fn descend_as(&mut self, channel: CaptureChannel, expr: &HirExpr) {
        let outer = std::mem::replace(&mut self.position, channel);
        walk_hir_expr(self, expr);
        self.position = outer;
    }

    /// A launch keeps every argument for the task's whole run, so none is a read-through.
    fn visit_launch(&mut self, spawn: &HirSpawn) {
        let outer = std::mem::replace(&mut self.position, CaptureChannel::Spawned);
        match &spawn.call.kind {
            HirExprKind::Call(call) => {
                if let HirCallTarget::Indirect(callee) = &call.target {
                    self.visit_expr(callee);
                }
                for arg in &call.args {
                    self.visit_expr(arg);
                }
            }
            _ => self.visit_expr(&spawn.call),
        }
        self.position = outer;
    }

    /// `e` is the bare parameter itself (through the identity-preserving
    /// casts) — the shape `let b = p` a relaxed policy reads as an alias.
    fn is_bare_param(&self, e: &HirExpr) -> bool {
        match &e.kind {
            HirExprKind::Param(_) => true,
            HirExprKind::SelfExpr => self.self_id.is_some(),
            HirExprKind::Cast(c) => self.is_bare_param(&c.expr),
            _ => false,
        }
    }

    /// `arg` is lent to a read-through call. Under [`CapturePolicy::lent_place_address`] an
    /// interior address is read as its place, so an index that leaks is still seen.
    fn lent_use(&mut self, arg: &HirExpr) {
        if let HirExprKind::AddrOf(place) = &arg.kind {
            let lent_as_the_param = match self.policy.lent_place_address {
                LentPlaceAddress::IsRead => true,
                LentPlaceAddress::CountsAsTaken => false,
            };
            if lent_as_the_param && !self.is_bare_param(place) {
                return self.read_use(place);
            }
        }
        self.read_use(arg)
    }

    /// The address-of node `expr`, which takes the address of `place`.
    ///
    /// This must run before the generic descent. The `Field` and `Index` arms would otherwise
    /// absorb the receiver as a read. Under [`InteriorAddress::FollowedByTheLedger`] an interior
    /// address is the read of its place. `&p` is the parameter's own slot and is still taken.
    fn address_of(&mut self, expr: &HirExpr, place: &HirExpr) {
        let followed = match self.policy.interior_address {
            InteriorAddress::FollowedByTheLedger => true,
            InteriorAddress::HandsItOn => false,
        };
        if followed && !self.is_bare_param(place) {
            return self.read_use(place);
        }
        if let Some(p) = place_root(place, self.self_id) {
            self.capture(p, CaptureChannel::AddressTaken);
        }
        // Descend regardless: `&p[q]` also leaks `q` if `q` is itself a
        // parameter reference in a leaking position.
        walk_hir_expr(self, expr);
    }

    /// `e` is used in a load-through / comparison position: dereferencing or
    /// comparing the pointer does not leak it. A bare (or cast) parameter
    /// receiver is absorbed; any other shape descends so a nested leak in a
    /// computed receiver is still seen.
    fn read_use(&mut self, e: &HirExpr) {
        match &e.kind {
            HirExprKind::Param(_) | HirExprKind::SelfExpr => {}
            HirExprKind::Cast(c) => self.read_use(&c.expr),
            _ => self.visit_expr(e),
        }
    }
}

impl HirVisit for ParamCaptureWalk<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        use HirExprKind as K;
        match &expr.kind {
            // Descent is per arm, so each arm must ask for it. An unvisited subtree is a
            // parameter use nobody classified.
            HirExprKind::Prefetch(_) => walk_hir_expr(self, expr),
            // A bare reference reaching the generic path leaks through a non-read position.
            K::Param(id) => self.capture(*id, self.position),
            K::SelfExpr => {
                if let Some(s) = self.self_id {
                    self.capture(s, self.position);
                }
            }
            // Load-through positions: the pointee is read, not captured.
            K::Field(f) | K::SafeField(f) => self.read_use(&f.receiver),
            K::Index(i) => {
                self.read_use(&i.receiver);
                self.read_use(&i.idx);
            }
            K::Deref(inner) => self.read_use(inner),
            K::ArrayLen(l) => self.read_use(&l.receiver),
            K::TupleAccess { base, .. } => self.read_use(base),
            K::ArithBinary(b) => {
                self.read_use(&b.lhs);
                self.read_use(&b.rhs);
            }
            K::CmpBinary(b) => {
                self.read_use(&b.lhs);
                self.read_use(&b.rhs);
            }
            K::LogicBinary(b) => {
                self.read_use(&b.lhs);
                self.read_use(&b.rhs);
            }
            K::BitBinary(b) => {
                self.read_use(&b.lhs);
                self.read_use(&b.rhs);
            }
            K::RangeBinary(r) => {
                self.read_use(&r.lo);
                self.read_use(&r.hi);
            }
            K::Unary(u) => self.read_use(&u.operand),
            K::TypeCheck(t) => self.read_use(&t.expr),
            // A captured parameter's reference escapes the frame. A captured local is irrelevant
            // here.
            K::Closure(c) => {
                for cap in &c.captures {
                    match cap.source {
                        CaptureSource::Param(pid) => {
                            self.capture(pid, CaptureChannel::ClosureCapture);
                        }
                        CaptureSource::SelfRecv => {
                            if let Some(s) = self.self_id {
                                self.capture(s, CaptureChannel::ClosureCapture);
                            }
                        }
                        CaptureSource::Local(_) => {}
                    }
                }
            }
            // These leaves carry no reference to a parameter of the analysed function.
            K::IntLiteral(_)
            | K::LayoutQuery(_)
            | K::FloatLiteral(_)
            | K::BoolLiteral(_)
            | K::CharLiteral(_)
            | K::StringLiteral(_)
            | K::NullLiteral
            | K::Local(_)
            | K::Global(_)
            | K::ScopedPath { .. }
            | K::FnValue(_)
            | K::EnvCapture(_)
            | K::Error => {}
            // No wildcard: a new variant must face the read-or-leak decision. An indirect callee
            // is an escape route of its own, so it is visited separately.
            K::Call(c) => {
                if let HirCallTarget::Indirect(callee) = &c.target {
                    self.visit_expr(callee);
                }
                for (i, arg) in c.args.iter().enumerate() {
                    let passed = PassedArgument {
                        target: &c.target,
                        slot: i,
                        call_value: &expr.ty,
                    };
                    if (self.policy.arg_is_read_through)(passed) {
                        self.lent_use(arg);
                    } else {
                        let outer =
                            std::mem::replace(&mut self.position, CaptureChannel::PassedToCall);
                        self.visit_expr(arg);
                        self.position = outer;
                    }
                }
            }
            K::AddrOf(inner) => self.address_of(expr, inner),
            // The parameter ends up inside the value being built, or in the assigned place.
            K::EnumCtor { .. }
            | K::StackAlloc(_)
            | K::ArenaAlloc(_)
            | K::HeapAlloc(_)
            | K::SharedAlloc(_)
            | K::NewArray(_)
            | K::StructInit(_)
            | K::ArrayInit(_)
            | K::HeapArrayInit { .. }
            | K::ArrayRepeat { .. }
            | K::ArrayConcat { .. }
            | K::TupleInit(_)
            | K::Assign(_) => self.descend_as(CaptureChannel::StoredAway, expr),
            K::Spawn(spawn) => self.visit_launch(spawn),
            K::Match(m)
                if self.policy.match_over_param == MatchOverParam::ReadsTheTag
                    && self.is_bare_param(&m.scrutinee) =>
            {
                for arm in &m.arms {
                    self.visit_match_arm(arm);
                }
            }
            K::StringConcat { .. }
            | K::Block(_)
            | K::Ternary(_)
            | K::Match(_)
            | K::MatchType(_)
            | K::NullCoalesce(_)
            | K::Compound(_)
            | K::IncDec(_)
            | K::Cast(_)
            | K::RefcountInc { .. }
            | K::RefcountDec { .. }
            | K::ShareOwned(_)
            | K::TryUnwrapShared(_)
            | K::Downgrade(_)
            | K::UpgradeWeak(_)
            | K::WeakDec(_)
            | K::Await(_)
            | K::HandleIsDone(_)
            | K::HandleIsAlive(_)
            | K::AwaitTimeout(_)
            | K::CoroCreate(_)
            | K::JoinCreate(_) => walk_hir_expr(self, expr),
        }
    }

    fn visit_stmt(&mut self, stmt: &HirStmt) {
        // `let b = p` is an alias or an escape, as the policy says (see
        // [`CapturePolicy::decl_rebind_is_alias`]). An alias absorbs the declaration whole.
        if self.policy.decl_rebind_is_alias {
            if let HirStmtKind::VariableDecl(d) = &stmt.kind {
                if let Some(init) = &d.init {
                    if self.is_bare_param(init) {
                        return;
                    }
                }
            }
        }
        // `super(args)` passes the receiver without spelling it. Handing the pointer to a
        // callee is a leak whether or not the argument list shows it.
        if let (HirStmtKind::SuperCall(call), Some(receiver)) = (&stmt.kind, self.self_id) {
            let read_through = (self.policy.super_call_is_read_through)(call);
            if !read_through {
                self.capture(receiver, CaptureChannel::PassedToCall);
            }
        }
        // Each statement names its own position, so a nested one does not inherit the outer.
        let channel = match &stmt.kind {
            HirStmtKind::Return(Some(_)) => CaptureChannel::Returned,
            HirStmtKind::Throw(_) => CaptureChannel::Thrown,
            HirStmtKind::VariableDecl(_) => CaptureChannel::BoundToLocal,
            // Named, not `_`: a new statement kind must say which position its values are in.
            HirStmtKind::Return(None)
            | HirStmtKind::Expression(_)
            | HirStmtKind::If(_)
            | HirStmtKind::While(_)
            | HirStmtKind::DoWhile(_)
            | HirStmtKind::ForLoop(_)
            | HirStmtKind::ForOf(_)
            | HirStmtKind::Break
            | HirStmtKind::Continue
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
            | HirStmtKind::DropEnumPayload { .. }
            | HirStmtKind::DropArray { .. }
            | HirStmtKind::DropClosureEnv { .. }
            | HirStmtKind::SuperCall(_)
            | HirStmtKind::Block(_)
            | HirStmtKind::LeaveTry(_)
            | HirStmtKind::ArrayFill(_)
            | HirStmtKind::ArrayCopy(_)
            | HirStmtKind::ArrayMove(_)
            | HirStmtKind::NestedItem(_)
            | HirStmtKind::Error => CaptureChannel::Other,
        };
        let outer = std::mem::replace(&mut self.position, channel);
        walk_hir_stmt(self, stmt);
        self.position = outer;
    }

    fn visit_lvalue(&mut self, lvalue: &HirLValue) {
        // A store through a parameter reads the pointer to compute the address, and does not
        // capture it. The stored value is visited separately and is still captured.
        match lvalue {
            HirLValue::Local(_) | HirLValue::Param(_) | HirLValue::Error => {}
            HirLValue::Field { receiver, .. } => self.read_use(receiver),
            HirLValue::Index { receiver, idx, .. } => {
                self.read_use(receiver);
                self.read_use(idx);
            }
            HirLValue::Deref(inner) => self.read_use(inner),
        }
    }
}
