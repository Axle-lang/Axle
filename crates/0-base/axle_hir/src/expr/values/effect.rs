//! What evaluating one expression node does beyond producing its value — the
//! single enumeration the "can this region move under me?" analyses ride.
//!
//! # Pipeline role
//!
//! A pass that evaluates something once where the program evaluates it many
//! times (a loop bound prechecked at the preheader, a guard replaced by one
//! precheck) must first rule out every node that could change what it relies
//! on. Two lists of the effectful kinds over one enum drift — a constructor
//! read as inert by one and as the call it is by the other — so
//! [`HirExprKind::effect`] states the
//! classification once and matches exhaustively, so a new kind breaks this
//! build until it is classified; each caller keeps its **policy** by matching
//! the small [`NodeEffect`] exhaustively in turn.
//!
//! # Entry / exit invariants
//!
//! Entry: any [`HirExpr`]. Exit: the effect of the node **itself**; a caller
//! still descends into the subexpressions to reach nested ones. The
//! classification never inspects stamped analysis facts except the
//! constructor disposition, which decides whether a call is emitted at all.

use crate::expr::{HirCallExpr, HirExpr, HirExprKind};

/// The effect of evaluating one node, children excluded.
#[derive(Debug, Clone, Copy)]
pub enum NodeEffect<'a> {
    /// A call: control goes to code that can store anywhere.
    Call(&'a HirCallExpr),
    /// An allocation whose constructor is invoked at this site — a call in all
    /// but name.
    Construct,
    /// Releases a buffer (`ShareOwned`, `TryUnwrapShared`, a strong or weak
    /// decrement), which at the last owner can run a user destructor.
    Release,
    /// Enters the task runtime: a launch, an `await`, a machine or join
    /// registration, a peek at the task table. Either another task runs or
    /// runtime code touches shared task state, so the region does not hold
    /// still across it; whether the frame is given up is
    /// [`SuspensionKind`](axle_hir_core::verdict::SuspensionKind)'s narrower question.
    TaskRuntime,
    /// Reads memory through an index or a pointer: the store that changes it
    /// names no binding.
    ReadIndirect,
    /// Reads a field, plain or optional (`receiver.f`, `receiver?.f`).
    ReadField,
    /// Stores to a place: an assignment, a compound assignment, `++` / `--`.
    Write,
    /// Hands out the address of its operand, opening a write channel the
    /// program does not name.
    AddressOf(&'a HirExpr),
    /// None of the above: literals, place reads of bindings, operators, value
    /// construction with no constructor call, casts, closure forms, the count
    /// increments, and a prefetch (which reads no value and writes nothing).
    Pure,
}

impl HirExprKind {
    /// The effect of evaluating this node — see [`NodeEffect`].
    ///
    /// Enumerated with no wildcard: the unsafe default for every caller is
    /// [`NodeEffect::Pure`], so a new kind must break this match rather than
    /// inherit it.
    pub fn effect(&self) -> NodeEffect<'_> {
        match self {
            HirExprKind::Call(c) => NodeEffect::Call(c),
            HirExprKind::StackAlloc(a)
            | HirExprKind::HeapAlloc(a)
            | HirExprKind::SharedAlloc(a) => {
                if a.ctor.emits_call() {
                    NodeEffect::Construct
                } else {
                    NodeEffect::Pure
                }
            }
            HirExprKind::ArenaAlloc(a) => {
                if a.ctor.emits_call() {
                    NodeEffect::Construct
                } else {
                    NodeEffect::Pure
                }
            }
            HirExprKind::ShareOwned(_)
            | HirExprKind::TryUnwrapShared(_)
            | HirExprKind::RefcountDec { .. }
            | HirExprKind::WeakDec(_) => NodeEffect::Release,
            HirExprKind::Spawn(_)
            | HirExprKind::AsyncBlock(_)
            | HirExprKind::Await(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::JoinCreate(_)
            | HirExprKind::HandleIsDone(_)
            | HirExprKind::HandleIsAlive(_) => NodeEffect::TaskRuntime,
            HirExprKind::Index(_) | HirExprKind::Deref(_) => NodeEffect::ReadIndirect,
            HirExprKind::Field(_) | HirExprKind::SafeField(_) => NodeEffect::ReadField,
            HirExprKind::Assign(_) | HirExprKind::Compound(_) | HirExprKind::IncDec(_) => {
                NodeEffect::Write
            }
            HirExprKind::AddrOf(inner) => NodeEffect::AddressOf(inner),
            HirExprKind::Prefetch(_)
            | HirExprKind::IntLiteral(_)
            | HirExprKind::LayoutQuery(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::StringLiteral(_)
            | HirExprKind::NullLiteral
            | HirExprKind::Local(_)
            | HirExprKind::Param(_)
            | HirExprKind::Global(_)
            | HirExprKind::ArrayLen(_)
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
            | HirExprKind::NewArray(_)
            | HirExprKind::StructInit(_)
            | HirExprKind::ArrayInit(_)
            | HirExprKind::HeapArrayInit { .. }
            | HirExprKind::ArrayRepeat { .. }
            | HirExprKind::ArrayConcat { .. }
            | HirExprKind::TupleInit(_)
            | HirExprKind::TupleAccess { .. }
            | HirExprKind::Block(_)
            | HirExprKind::Ternary(_)
            | HirExprKind::Match(_)
            | HirExprKind::MatchType(_)
            | HirExprKind::NullCoalesce(_)
            | HirExprKind::RefcountInc { .. }
            | HirExprKind::Downgrade(_)
            | HirExprKind::UpgradeWeak(_)
            | HirExprKind::Cast(_)
            | HirExprKind::TypeCheck(_)
            | HirExprKind::Lambda(_)
            | HirExprKind::FnValue(_)
            | HirExprKind::Closure(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Error => NodeEffect::Pure,
        }
    }
}
