//! The single source for "which parameters does this body let escape" — one
//! read-only walk marking every parameter whose pointer reaches a position
//! that is not a pure load-through / comparison.
//!
//! Two passes reason about parameter capture and must agree exactly, or a
//! wrong verdict frees a block another owner still references (a
//! use-after-free with no diagnostic):
//!
//! - [`param_rc_convention`](crate::hir_passes::param_rc_convention) runs in
//!   the **check** phase and reads this set to keep a `Shared<T>` parameter on
//!   the `Consumes` floor whenever its reference escapes.
//! - [`param_ref_attrs`](crate::hir_analyses::param_ref_attrs) runs in the
//!   later **analyses** phase and reads the same set to withhold
//!   `readonly` / `writeonly` / `nocapture` from any captured pointer.
//!
//! The two run in different phases, so they cannot share a stamped HIR field;
//! the shared unit is therefore this walker. It is the sound
//! over-approximation of "escapes": the only parameter use that leaves the
//! pointer provably clean is a load *through* it (a field / element / deref /
//! tuple read, an arithmetic / comparison operand) — *every other* syntactic
//! occurrence of the bare parameter (a call argument, a store, a `return`, a
//! `throw`, an aggregate element, a copy into a local, `&p`, a `spawn`, a
//! closure capture, an `own ↔ Shared` transition) marks it captured. A bare
//! parameter reaching the generic descent is captured by the backstop arm, so
//! an unmodelled leak defaults to *captured* — never to a false clean bit.
//!
//! Entry: a lowered function body plus its receiver id (`self`, when the
//! function is a method / constructor). Exit: the set of `ParamId.0` whose
//! pointer escapes the frame.

use axle_hir::visitor::{walk_hir_expr, HirVisit};
use axle_hir::{HirBlock, HirCallTarget, HirExpr, HirExprKind, HirLValue};
use std::collections::HashSet;

/// Whether handing a parameter to argument slot `i` of `target` is a
/// **read-through** rather than a capture.
///
/// The walk's default answer is *no*: a call argument captures, because the
/// callee might keep it. That default is what the `nocapture` attribute and
/// the `Shared<T>` refcount elision are built on, and it is deliberately
/// untouched — [`captured_params`] passes a policy that always answers "no",
/// so both keep their exact previous behaviour.
///
/// A consumer that can *prove* a particular callee does not keep the
/// argument passes its own policy through [`captured_params_with`]. The proof
/// is the consumer's to make and to justify, because it is the consumer that
/// pays for a wrong one.
pub(crate) type ArgIsReadThrough<'a> = &'a dyn Fn(&HirCallTarget, usize) -> bool;

/// Collect the ids (`ParamId.0`) of every parameter whose pointer *escapes*
/// `body` — reaches any position that is not a pure load-through / comparison.
///
/// `self_id` is the receiver parameter id when the enclosing function is a
/// method / constructor, so a bare `SelfExpr` roots like a `Param`.
pub(crate) fn captured_params(body: &HirBlock, self_id: Option<u32>) -> HashSet<u32> {
    captured_params_with(body, self_id, &|_, _| false)
}

/// [`captured_params`] with a caller-supplied verdict on call arguments — the
/// one position where a consumer holding a retention proof can say more than
/// "assume the callee keeps it".
///
/// Everything else is unchanged, including the backstop: a bare parameter
/// reaching the generic descent is still captured, so a policy that clears a
/// call argument narrows exactly that argument and nothing else.
pub(crate) fn captured_params_with(
    body: &HirBlock,
    self_id: Option<u32>,
    arg_is_read_through: ArgIsReadThrough<'_>,
) -> HashSet<u32> {
    let mut walk = ParamCaptureWalk {
        captured: HashSet::new(),
        self_id,
        arg_is_read_through,
    };
    walk.visit_block(body);
    walk.captured
}

/// One body walk collecting the parameter ids whose reference escapes — the
/// sole copy of the capture / escape enumeration the two consumer passes read.
struct ParamCaptureWalk<'a> {
    /// `ParamId.0` of every parameter whose reference escapes the frame.
    captured: HashSet<u32>,
    /// The receiver parameter id (`self`) when this is a method /
    /// constructor, so a bare `SelfExpr` roots like `Param`.
    self_id: Option<u32>,
    /// The consumer's verdict on a call argument — see [`ArgIsReadThrough`].
    arg_is_read_through: ArgIsReadThrough<'a>,
}

impl ParamCaptureWalk<'_> {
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
                    if (self.arg_is_read_through)(&c.target, i) {
                        self.read_use(arg);
                    } else {
                        self.visit_expr(arg);
                    }
                }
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
            | K::AddrOf(_)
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

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{
        FunctionId, HirAssignExpr, HirCallExpr, HirCallTarget, HirFieldExpr, HirNodeId, HirStmt,
        HirStmtKind, HirType, ParamId, TypeId,
    };

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn ptr_ty() -> HirType {
        HirType::HeapOwned(Box::new(HirType::User(TypeId::new(1))))
    }

    fn ex(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), sp(), ptr_ty(), kind)
    }

    fn param(id: u32) -> HirExpr {
        ex(HirExprKind::Param(ParamId::new(id)))
    }

    fn field(recv: HirExpr) -> HirExpr {
        ex(HirExprKind::Field(HirFieldExpr {
            receiver: Box::new(recv),
            index: 0,
            origin: TypeId::new(1),
            load_attrs: Default::default(),
        }))
    }

    fn field_lv(recv: HirExpr) -> HirLValue {
        HirLValue::Field {
            receiver: Box::new(recv),
            index: 0,
            origin: TypeId::new(1),
        }
    }

    fn expr_stmt(e: HirExpr) -> HirStmt {
        HirStmt::new(HirStmtKind::Expression(e), sp())
    }

    fn ret(e: HirExpr) -> HirStmt {
        HirStmt::new(HirStmtKind::Return(Some(e)), sp())
    }

    fn captured(stmts: Vec<HirStmt>, self_id: Option<u32>) -> HashSet<u32> {
        captured_params(&HirBlock::new(stmts, sp()), self_id)
    }

    /// Returning a bare parameter hands its pointer to the caller → captured.
    #[test]
    fn test_captured_params_return_marks_captured() {
        assert!(captured(vec![ret(param(0))], None).contains(&0));
    }

    /// Storing a parameter into a field co-owns its pointer → captured; the
    /// write base is a read receiver, not itself captured.
    #[test]
    fn test_captured_params_field_store_value_marks_captured() {
        // `p1.f = p0` — p0's pointer is stored (captured), p1 is a write base.
        let store = ex(HirExprKind::Assign(HirAssignExpr {
            target: field_lv(param(1)),
            value: Box::new(param(0)),
        }));
        let cap = captured(vec![expr_stmt(store)], None);
        assert!(cap.contains(&0), "the stored parameter is captured");
        assert!(!cap.contains(&1), "the write base is not captured");
    }

    /// A read of a parameter's pointee (`p.f`) is a load-through, never a
    /// capture.
    #[test]
    fn test_captured_params_field_read_is_clean() {
        assert!(!captured(vec![expr_stmt(field(param(0)))], None).contains(&0));
    }

    /// A call argument may be retained by the callee → captured.
    #[test]
    fn test_captured_params_call_argument_marks_captured() {
        let call = ex(HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Function(FunctionId::new(0)),
            args: vec![param(0)],
            callee_span: sp(),
            effect: Default::default(),
        }));
        assert!(captured(vec![expr_stmt(call)], None).contains(&0));
    }

    /// A bare `SelfExpr` roots to the receiver id and is captured when it
    /// escapes.
    #[test]
    fn test_captured_params_self_return_marks_receiver() {
        let self_ret = ret(ex(HirExprKind::SelfExpr));
        assert!(captured(vec![self_ret], Some(7)).contains(&7));
    }
}
