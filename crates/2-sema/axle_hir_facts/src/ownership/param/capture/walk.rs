//! The walk itself: one pass over a body, marking every parameter whose
//! pointer reaches a position that is not a pure load-through.
//!
//! Split from the entry points so the *enumeration* — which arms absorb a
//! receiver, which leak it, which relax under a [`CapturePolicy`] — reads as
//! one exhaustive list rather than as an appendix to the API.

use std::collections::HashSet;

use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{HirCallTarget, HirExpr, HirExprKind, HirLValue, HirStmt, HirStmtKind};

use super::{place_root, CapturePolicy};

/// One body walk collecting the parameter ids whose reference escapes — the
/// sole copy of the capture / escape enumeration the two consumer passes read.
pub(super) struct ParamCaptureWalk<'a> {
    /// `ParamId.0` of every parameter whose reference escapes the frame.
    pub(super) captured: HashSet<u32>,
    /// The receiver parameter id (`self`) when this is a method /
    /// constructor, so a bare `SelfExpr` roots like `Param`.
    pub(super) self_id: Option<u32>,
    /// What this consumer has proved about the two relaxable positions.
    pub(super) policy: CapturePolicy<'a>,
}

impl ParamCaptureWalk<'_> {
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
            K::Param(id) => {
                self.captured.insert(id.0);
            }
            K::SelfExpr => {
                if let Some(s) = self.self_id {
                    self.captured.insert(s);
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
                        axle_hir::CaptureSource::Param(pid) => {
                            self.captured.insert(pid.0);
                        }
                        axle_hir::CaptureSource::SelfRecv => {
                            if let Some(s) = self.self_id {
                                self.captured.insert(s);
                            }
                        }
                        axle_hir::CaptureSource::Local(_) => {}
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
            | K::Lambda(_)
            | K::FnValue(_)
            | K::EnvCapture(_)
            | K::Error => {}
            // Every other form is a leaking value position (a store target
            // roots through `visit_lvalue`, and every value operand descends
            // here): a bare / cast parameter in any child is captured by the
            // arms above. Enumerated (no wildcard) so a NEW variant — a new
            // leak shape especially — breaks the build and forces a
            // conscious read-vs-leak decision (CONV-003).
            // A call argument captures unless the consumer's policy proves
            // otherwise for that exact slot. Only the cleared arguments are
            // read through; every other one descends into the generic path
            // and is captured there as before.
            //
            // An indirect call carries its callee as an expression, and that
            // expression is not an argument — it is descended into separately,
            // exactly as `walk_hir_expr` does, so a parameter *called through*
            // still reaches the backstop. Hand-rolling this arm without it is
            // how the one escape route a call node has besides its arguments
            // stops being seen.
            K::Call(c) => {
                if let HirCallTarget::Indirect(callee) = &c.target {
                    self.visit_expr(callee);
                }
                for (i, arg) in c.args.iter().enumerate() {
                    if (self.policy.arg_is_read_through)(&c.target, i) {
                        self.read_use(arg);
                    } else {
                        self.visit_expr(arg);
                    }
                }
            }
            // `&p.f` / `&p[i]` mints an INTERIOR pointer carrying the
            // parameter's provenance and hands it out. It is not a
            // load-through: nothing is read here, an address is produced, and
            // whoever receives it may write through it or retain it past the
            // call. Intercepting before the generic descent is the point — the
            // `Field` / `Index` arms below would absorb the receiver as a read
            // and leave the parameter provably clean, which it is not.
            K::AddrOf(inner) => {
                if let Some(p) = place_root(inner, self.self_id) {
                    self.captured.insert(p);
                }
                // Descend regardless: `&p[q]` also leaks `q` if `q` is itself a
                // parameter reference in a leaking position.
                walk_hir_expr(self, expr);
            }
            K::EnumCtor { .. }
            | K::StackAlloc(_)
            | K::ArenaAlloc(_)
            | K::HeapAlloc(_)
            | K::SharedAlloc(_)
            | K::MallocArray(_)
            | K::StructInit(_)
            | K::ArrayInit(_)
            | K::HeapArrayInit { .. }
            | K::ArrayRepeat { .. }
            | K::ArrayConcat { .. }
            | K::TupleInit(_)
            | K::StringConcat { .. }
            | K::Block(_)
            | K::AsyncBlock(_)
            | K::Ternary(_)
            | K::Match(_)
            | K::MatchType(_)
            | K::NullCoalesce(_)
            | K::Assign(_)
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
            | K::Spawn(_)
            | K::Await(_)
            | K::TaskIsAlive(_)
            | K::FutureIsDone(_)
            | K::AwaitTimeout(_)
            | K::CoroCreate(_)
            | K::JoinCreate(_) => walk_hir_expr(self, expr),
        }
    }

    fn visit_stmt(&mut self, stmt: &HirStmt) {
        // `let b = p` gives the parameter's storage a second *name*. Whether
        // that is an escape or an alias is the consumer's structure to answer,
        // not this walk's — see [`CapturePolicy::decl_rebind_is_alias`]. The
        // declaration is absorbed whole when it is an alias, so the bare
        // parameter never reaches the backstop arm below; anything else in the
        // statement is still descended into.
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
        // [`HirSuperCall`](axle_hir::HirSuperCall) carries the arguments only,
        // and codegen synthesises the `self` pointer at the call site. A walk
        // that classifies *occurrences of the spelling* therefore reads a
        // constructor whose `self` is never used and answers "clean" — which
        // is a `readonly` on a pointer the base constructor writes through, and
        // permission for `-O2` to delete every store it made.
        //
        // The question the walk answers is whether the pointer reaches a
        // position that is not a pure load-through. Handing it to a callee is
        // such a position whether or not the argument list spells it out.
        if let HirStmtKind::SuperCall(_) = &stmt.kind {
            if let Some(s) = self.self_id {
                self.captured.insert(s);
            }
        }
        walk_hir_stmt(self, stmt);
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
