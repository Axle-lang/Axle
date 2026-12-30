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

    /// A launch keeps every argument for the whole run of the task, so none of
    /// them is a read-through even when the callee's own signature would be:
    /// the policy answers for a call that returns, not for one that outlives
    /// this frame. The target and any non-argument operand walk as usual.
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

    /// `arg` is lent to a call the policy reads through. Under
    /// [`CapturePolicy::lent_place_address`] an address inside what a
    /// parameter points at is lent as the parameter is: the place is read for
    /// its operands, so an index that leaks is still seen.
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
    /// `&p.f` / `&p[i]` mints an interior pointer carrying the parameter's
    /// provenance and hands it out. It is not a load-through: nothing is read
    /// here, an address is produced, and whoever receives it may write through
    /// it or retain it past the call. Intercepting before the generic descent
    /// is the point — the `Field` / `Index` arms would absorb the receiver as a
    /// read and leave the parameter provably clean, which it is not.
    ///
    /// Under [`InteriorAddress::FollowedByTheLedger`] the consumer follows the
    /// pointer itself, so an interior address is the read of its place; `&p`
    /// is the parameter's own slot and is still taken.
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
            // Descent is per-arm here, so the hint has to ask for it. This walk
            // is the over-approximation backstop `nocapture` rests on, and an
            // unvisited subtree is not an over-approximation — it is a
            // parameter use nobody classified.
            HirExprKind::Prefetch(_) => walk_hir_expr(self, expr),
            // A bare reference reaching the generic path leaks the pointer
            // through a non-read position → captured (the backstop that
            // keeps the over-approximation sound).
            K::Param(id) => self.capture(*id, self.position),
            K::SelfExpr => {
                if let Some(s) = self.self_id {
                    self.capture(s, self.position);
                }
            }
            // Load-through positions: the receiver's pointee is read, not
            // captured. `read_use` absorbs a bare receiver / descends a
            // computed one.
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
            // A capturing closure moves its captured bindings into an
            // environment; a captured PARAMETER's reference escapes the
            // frame. A captured local is irrelevant to parameter facts.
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
            // Leaves carrying no parameter reference: a `Lambda` / `FnValue`
            // is a hoisted-body reference with no enclosing parameter, and
            // an `EnvCapture` reads the closure environment inside the
            // hoisted body — never a parameter of the analysed function.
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
            // Enumerated (no wildcard): a new variant must break the build and
            // face the read-vs-leak decision. An indirect call carries its
            // callee as an expression, not an argument — descended separately,
            // it is the escape route a call node has besides its arguments.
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
            // The parameter ends up inside the value being built or in the place
            // assigned to.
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
        // `let b = p` gives the parameter's storage a second *name*; whether
        // that is an escape or an alias is the consumer's structure to answer,
        // not this walk's (see [`CapturePolicy::decl_rebind_is_alias`]). An
        // alias absorbs the declaration whole, so the bare parameter never
        // reaches the backstop arm below; anything else is descended into.
        if self.policy.decl_rebind_is_alias {
            if let HirStmtKind::VariableDecl(d) = &stmt.kind {
                if let Some(init) = &d.init {
                    if self.is_bare_param(init) {
                        return;
                    }
                }
            }
        }
        // `super(args)` is a call whose receiver is not written down:
        // [`HirSuperCall`](axle_hir::stmt::HirSuperCall) carries the arguments only,
        // and codegen synthesises the `self` pointer at the call site. A walk
        // that classifies *occurrences of the spelling* therefore reads a
        // constructor whose `self` is never used and answers "clean" — which
        // is a `readonly` on a pointer the base constructor writes through, and
        // permission for `-O2` to delete every store it made.
        //
        // The question the walk answers is whether the pointer reaches a
        // position that is not a pure load-through. Handing it to a callee is
        // such a position whether or not the argument list spells it out.
        if let (HirStmtKind::SuperCall(call), Some(receiver)) = (&stmt.kind, self.self_id) {
            let read_through = (self.policy.super_call_is_read_through)(call);
            if !read_through {
                self.capture(receiver, CaptureChannel::PassedToCall);
            }
        }
        // Every statement names its own position, so a statement nested in a
        // value block does not inherit the enclosing expression's.
        let channel = match &stmt.kind {
            HirStmtKind::Return(Some(_)) => CaptureChannel::Returned,
            HirStmtKind::Throw(_) => CaptureChannel::Thrown,
            HirStmtKind::VariableDecl(_) => CaptureChannel::BoundToLocal,
            // Named rather than swallowed by a `_`: a statement kind added later has
            // to say which position a value in it is in.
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
        // A store *through* a parameter (`p.f = …`, `p[i] = …`, `*p = …`)
        // reads the pointer to compute the address but does not capture it —
        // treat the write base as a read receiver. A bare local / param slot
        // rebind writes through no pointee. The stored VALUE descends
        // separately (via the `Assign` value in `walk_hir_expr`), so a
        // parameter *stored into* a place is still captured by `visit_expr`.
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
