//! The operands of an expression that land in a position giving the value a
//! second name — the one rule both reclaim stages read.
//!
//! The flow-insensitive floor ([`super::local_reclaim`]) and the flow-sensitive
//! refinement ([`super::local_cfg`]) each walk a body to find the locals whose
//! value is aliased out, and the reclaim is sound only while they agree. This
//! file states the aliasing positions once, over every `HirExprKind`, so a new
//! variant forces a decision here rather than passing through a wildcard in one
//! of two walkers.

use axle_hir::expr::{HirArraySegment, HirExpr, HirExprKind};

use axle_sema_facts::ownership::reclaim::ctor_alloc_args;
use axle_sema_facts::ownership::retention::OwnershipFacts;

/// The operands of `expr` itself (not of its sub-expressions) that a local's
/// value flows into as a second owner: the value of a store, an argument any
/// party keeps past the call (the callee, a container it fills, the coroutine
/// frame of an `async` callee), an element / field / payload of an aggregate,
/// an argument a constructed object retains, and the operand a `share`
/// consumes.
///
/// The call answer is [`OwnershipFacts::holders_of`] whole, the widest one the
/// move collector (`bindings::moved_out`) can give: a reclaim reads its escapes
/// here and nowhere else, so an argument the collector calls moved and this
/// rule calls lent would free storage its new holder still reads.
///
/// A read *out of* an operand (`s[i]`, a borrowed argument, a spread source
/// whose slots are copied) is not an aliasing position.
///
/// A capturing closure contributes none: a capture is a `CaptureSource`, and
/// sema admits only a by-value scalar or a `Shared<T>` (E0731 refuses every
/// other owned type). Neither is a reclaim candidate — a scalar owns nothing,
/// and `Shared` is balanced rather than released once
/// (`ReclaimableTypes::admits`) — so no captured local can be freed under a live
/// closure. An `EnvCapture` reads the environment inside the hoisted body,
/// where the captures are that function's own locals.
pub(super) fn aliased_operands<'e>(expr: &'e HirExpr, facts: &OwnershipFacts) -> Vec<&'e HirExpr> {
    let mut operands: Vec<&HirExpr> = Vec::new();
    match &expr.kind {
        HirExprKind::Assign(a) => operands.push(&a.value),
        HirExprKind::Compound(c) => operands.push(&c.value),
        HirExprKind::Call(call) => operands.extend(
            call.args
                .iter()
                .enumerate()
                .filter(|(i, _)| facts.holders_of(&call.target, *i).any())
                .map(|(_, arg)| arg),
        ),
        HirExprKind::ShareOwned(inner) => operands.push(inner),
        HirExprKind::StructInit(init) => operands.extend(init.fields.iter().map(|f| &f.value)),
        HirExprKind::ArrayInit(elements)
        | HirExprKind::TupleInit(elements)
        | HirExprKind::HeapArrayInit { elements, .. } => operands.extend(elements),
        HirExprKind::ArrayRepeat { value, .. } => operands.push(value),
        HirExprKind::EnumCtor { payload, .. } => operands.extend(payload),
        HirExprKind::ArrayConcat { segments, .. } => {
            operands.extend(segments.iter().filter_map(|segment| match segment {
                HirArraySegment::One(element) => Some(element),
                HirArraySegment::Spread(_) => None,
            }));
        }
        // An allocation's constructor arguments are read through
        // `ctor_alloc_args` below.
        HirExprKind::HeapAlloc(_)
        | HirExprKind::StackAlloc(_)
        | HirExprKind::ArenaAlloc(_)
        | HirExprKind::SharedAlloc(_) => {}
        // No operand of these lands in an aliasing position: leaves and reads,
        // operators and casts, control-flow forms (their branches are reached by
        // the walk), the handle / refcount / coroutine forms, and the function
        // values.
        HirExprKind::IntLiteral(_)
        | HirExprKind::FloatLiteral(_)
        | HirExprKind::BoolLiteral(_)
        | HirExprKind::CharLiteral(_)
        | HirExprKind::StringLiteral(_)
        | HirExprKind::NullLiteral
        | HirExprKind::Local(_)
        | HirExprKind::Param(_)
        | HirExprKind::Global(_)
        | HirExprKind::Field(_)
        | HirExprKind::SafeField(_)
        | HirExprKind::Index(_)
        | HirExprKind::ArrayLen(_)
        | HirExprKind::ScopedPath { .. }
        | HirExprKind::SelfExpr
        | HirExprKind::ArithBinary(_)
        | HirExprKind::CmpBinary(_)
        | HirExprKind::LogicBinary(_)
        | HirExprKind::BitBinary(_)
        | HirExprKind::RangeBinary(_)
        | HirExprKind::StringConcat { .. }
        | HirExprKind::Unary(_)
        | HirExprKind::NewArray(_)
        | HirExprKind::TupleAccess { .. }
        | HirExprKind::Block(_)
        | HirExprKind::Ternary(_)
        | HirExprKind::Match(_)
        | HirExprKind::MatchType(_)
        | HirExprKind::NullCoalesce(_)
        | HirExprKind::IncDec(_)
        | HirExprKind::Deref(_)
        | HirExprKind::AddrOf(_)
        | HirExprKind::RefcountInc { .. }
        | HirExprKind::RefcountDec { .. }
        | HirExprKind::TryUnwrapShared(_)
        | HirExprKind::Downgrade(_)
        | HirExprKind::UpgradeWeak(_)
        | HirExprKind::WeakDec(_)
        | HirExprKind::LayoutQuery(_)
        | HirExprKind::Cast(_)
        | HirExprKind::TypeCheck(_)
        | HirExprKind::Spawn(_)
        | HirExprKind::AsyncBlock(_)
        | HirExprKind::Await(_)
        | HirExprKind::HandleIsDone(_)
        | HirExprKind::HandleIsAlive(_)
        | HirExprKind::AwaitTimeout(_)
        | HirExprKind::CoroCreate(_)
        | HirExprKind::JoinCreate(_)
        | HirExprKind::Lambda(_)
        | HirExprKind::FnValue(_)
        | HirExprKind::Closure(_)
        | HirExprKind::EnvCapture(_)
        | HirExprKind::Prefetch(_)
        | HirExprKind::Error => {}
    }
    if let Some(args) = ctor_alloc_args(expr) {
        operands.extend(args);
    }
    operands
}
