//! Which *place* an expression names, when a lowerer needs the stamped fact
//! about that place rather than the expression's value.
//!
//! The rest of this folder reads a fact off a node the caller already
//! identified — `read::class::inlined_child(cg, ty, index)` is asked about a
//! `(class, field)` pair the caller has in hand. A statement lowerer does not:
//! it is handed one `HirExpr` and has to recover the pair before it can ask.
//!
//! That recovery is a **variant unpacking**, not a decision — the answer still
//! comes from `inline_fields`, and an expression that names no field takes the
//! ordinary path. It lives here, in the reading surface, so the statement
//! dispatcher stays a routing table and the lowerer that acts on the answer is
//! the one that asks the question.
//!
//! [`is_a_binding`] holds a `match` scrutinee to the shapes a stamped payload
//! move was proved on. Nothing is derived — the stamp that asked for it names
//! the binder, not the place.
//!
//! [`receiver_form`] unpacks the place an indexed, measured or written receiver
//! names, for the address resolution in `mem/index/receiver.rs`. The form is the
//! variant itself, with its payload: what the address is built from given the
//! form is the type's answer (`HirType::slot_holds_buffer_pointer`), asked by
//! the lowerer that emits it.

use axle_hir_core::ids::{LocalId, ParamId};
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::verdict::ParamRcConvention;

use axle_hir::expr::{HirExpr, HirExprKind, HirFieldExpr, HirIndexExpr};

use super::class;
use crate::error::{internal_err, msg, CodegenError};
use crate::ProgramCodegen;

/// Whether a `match` scrutinee is a binding: a bare local, or the frame field
/// that keeps one in a machine. Its storage is what a stamped payload-binder
/// move clears.
///
/// The sema stamp that asks for this covers only a local, so another shape
/// beside a stamped binder is a compiler fault the caller reports.
pub(crate) fn is_a_binding(expr: &HirExpr) -> bool {
    matches!(expr.kind, HirExprKind::Local(_) | HirExprKind::Field(_))
}

/// The parameter an argument reads whole, when it is a bare `Param`.
///
/// A variant unpacking, not a decision: a call's read-only-forwarding stamp names
/// the parameter it forwards, and the lowerer holds that name against the
/// argument it is handed. `None` for every other shape.
pub(crate) fn param_read(expr: &HirExpr) -> Option<ParamId> {
    match &expr.kind {
        HirExprKind::Param(id) => Some(*id),
        _ => None,
    }
}

/// Refuses a release operand that names a class stored **inside** its parent.
///
/// A sub-object has no allocation of its own: `hir_analyses::field_inline`
/// deletes every release statement over one, so reaching a lowerer with one is
/// a fault upstream, and lowering it would hand the allocator an interior
/// pointer.
pub(crate) fn refuse_inlined_release(
    cg: &ProgramCodegen<'_, '_>,
    operand: &HirExpr,
) -> Result<(), CodegenError> {
    let HirExprKind::Field(f) = &operand.kind else {
        return Ok(());
    };
    match class::inlined_child(cg, f.origin, f.index) {
        Some(child) => Err(internal_err(msg::release_of_inlined_field(child))),
        None => Ok(()),
    }
}

/// Refuses a count decrement over a parameter sema proved `Borrows`.
///
/// Such a parameter never received a co-ownership increment, so a decrement
/// would take a count nobody gave and free a block its caller still owns. Sema
/// emits no count operation on one; this makes that guarantee local instead of
/// a property only the corpus checks.
pub(crate) fn refuse_borrowed_release(
    cg: &ProgramCodegen<'_, '_>,
    operand: &HirExpr,
) -> Result<(), CodegenError> {
    let HirExprKind::Param(id) = &operand.kind else {
        return Ok(());
    };
    let borrows = cg
        .current_param(*id)
        .is_some_and(|param| param.rc_convention == ParamRcConvention::Borrows);
    match borrows {
        true => Err(internal_err(msg::refcount_dec_of_borrowed_parameter(*id))),
        false => Ok(()),
    }
}

/// The indexed access `expr` is, or `None` when it is any other shape.
pub(crate) fn indexed_element(expr: &HirExpr) -> Option<&HirIndexExpr> {
    match &expr.kind {
        HirExprKind::Index(ix) => Some(ix),
        _ => None,
    }
}

/// The place a receiver names, as far as addressing its storage is concerned.
#[derive(Clone, Copy)]
pub(crate) enum ReceiverForm<'e> {
    /// A local binding: its slot is the storage, or holds its address.
    Local(LocalId),
    /// A parameter binding.
    Param(ParamId),
    /// `parent.field`: addressed inside the parent's own storage.
    Field(&'e HirFieldExpr),
    /// `parent[i]`: addressed through the shared index GEP, as a place.
    Index(&'e HirIndexExpr),
    /// `tuple.N`: addressed inside the tuple's own storage.
    TupleElement {
        tuple: &'e HirExpr,
        index: FieldIndex,
    },
    /// `*p`: the pointer itself is the address.
    Deref(&'e HirExpr),
    /// Any other expression: it names no storage of its own, so its value is
    /// the only thing to address.
    Computed,
}

/// The form of `receiver`. Every `HirExprKind` is named and none is caught by a
/// wildcard, so a variant added to the HIR breaks here until it is classified.
pub(crate) fn receiver_form(receiver: &HirExpr) -> ReceiverForm<'_> {
    match &receiver.kind {
        HirExprKind::Local(id) => ReceiverForm::Local(*id),
        HirExprKind::Param(id) => ReceiverForm::Param(*id),
        HirExprKind::Field(field) => ReceiverForm::Field(field),
        HirExprKind::Index(index) => ReceiverForm::Index(index),
        HirExprKind::TupleAccess { base, index } => ReceiverForm::TupleElement {
            tuple: base,
            index: *index,
        },
        HirExprKind::Deref(inner) => ReceiverForm::Deref(inner),
        HirExprKind::IntLiteral(_)
        | HirExprKind::FloatLiteral(_)
        | HirExprKind::BoolLiteral(_)
        | HirExprKind::CharLiteral(_)
        | HirExprKind::StringLiteral(_)
        | HirExprKind::NullLiteral
        | HirExprKind::Global(_)
        | HirExprKind::SafeField(_)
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
        | HirExprKind::Call(_)
        | HirExprKind::StackAlloc(_)
        | HirExprKind::ArenaAlloc(_)
        | HirExprKind::HeapAlloc(_)
        | HirExprKind::SharedAlloc(_)
        | HirExprKind::NewArray(_)
        | HirExprKind::StructInit(_)
        | HirExprKind::ArrayInit(_)
        | HirExprKind::HeapArrayInit { .. }
        | HirExprKind::ArrayRepeat { .. }
        | HirExprKind::ArrayConcat { .. }
        | HirExprKind::TupleInit(_)
        | HirExprKind::Block(_)
        | HirExprKind::Ternary(_)
        | HirExprKind::Match(_)
        | HirExprKind::MatchType(_)
        | HirExprKind::NullCoalesce(_)
        | HirExprKind::Assign(_)
        | HirExprKind::Compound(_)
        | HirExprKind::IncDec(_)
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
        | HirExprKind::Spawn(_)
        | HirExprKind::Await(_)
        | HirExprKind::HandleIsDone(_)
        | HirExprKind::HandleIsAlive(_)
        | HirExprKind::AwaitTimeout(_)
        | HirExprKind::CoroCreate(_)
        | HirExprKind::JoinCreate(_)
        | HirExprKind::FnValue(_)
        | HirExprKind::Closure(_)
        | HirExprKind::EnvCapture(_)
        | HirExprKind::Prefetch(_)
        | HirExprKind::Error => ReceiverForm::Computed,
    }
}
