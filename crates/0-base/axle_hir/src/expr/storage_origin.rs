//! The one exhaustive reading of what an expression is, as a source of storage.
//!
//! Every question of the form "does this expression make storage the receiver
//! solely owns" starts from [`HirExpr::storage_origin`]: one `match` over every
//! `HirExprKind`, no wildcard, so a new variant breaks here and nowhere else.
//! The questions differ in how far they look through wrappers, whether they
//! count a stack object, and what they ask of a struct's fields; each is a named
//! projection on `HirExpr` or a `match` over the origin, never a second walk of
//! the expression kinds.

use crate::expr::{HirBlock, HirCallExpr, HirExpr, HirExprKind};
use crate::{HirAllocation, LocalId, ParamId};

/// Where the storage an expression evaluates to comes from, read off the node
/// alone: no wrapper is peeled and no callee or tier is consulted.
#[derive(Clone, Copy, Debug)]
pub enum StorageOrigin<'e> {
    /// `new T(..)`: one heap object, with its construction facts.
    Object(&'e HirAllocation),
    /// A stack or arena object: the frame reclaims it, no release frees it.
    FrameObject,
    /// `share new` or a count raised on an owned value: released through its
    /// count.
    CountedObject,
    /// A lambda or closure: released through its environment's teardown.
    Environment,
    /// `new T[n]`: a zeroed buffer whose slots read null until written.
    ZeroedBuffer,
    /// An array literal: a buffer filled at construction by these elements.
    ArrayLiteral(&'e [HirExpr]),
    /// `T[n](value)`: one value written into every slot.
    ArrayRepeat,
    /// A buffer copied from other arrays.
    ArrayConcat,
    /// A `string` copied from other strings.
    StringConcat,
    /// A call: its result is fresh only when the callee hands it over.
    Call(&'e HirCallExpr),
    /// An awaited result or an awaited join.
    Awaited,
    /// A launch whose value arrives later: a spawn, an async block, a coroutine.
    Launch,
    /// A struct literal: a value with no header of its own.
    StructLiteral,
    /// An enum constructor: an inline value.
    EnumLiteral,
    /// A tuple literal: an inline value.
    TupleLiteral,
    /// A block in value position; its tail is the value.
    Block(&'e HirBlock),
    /// A `?:`, a `match`, a `match type` or a `??`: one of several values.
    Branch,
    /// A cast: the same storage under another type.
    Cast,
    /// The `null` literal.
    Null,
    /// A string literal: static storage nobody releases.
    StringLiteral,
    /// A read of a local.
    LocalRead(LocalId),
    /// A read of a parameter.
    ParamRead(ParamId),
    /// A read of storage that already existed: a field, a slot, a global.
    OtherRead,
    /// A scalar, a query or an effect: no storage.
    NoStorage,
}

impl HirExpr {
    /// Where the storage `self` evaluates to comes from. The node is read bare:
    /// a reader that looks through casts or blocks peels first.
    pub fn storage_origin(&self) -> StorageOrigin<'_> {
        match &self.kind {
            HirExprKind::HeapAlloc(alloc) => StorageOrigin::Object(alloc),
            HirExprKind::StackAlloc(_) | HirExprKind::ArenaAlloc(_) => StorageOrigin::FrameObject,
            HirExprKind::SharedAlloc(_) | HirExprKind::ShareOwned(_) => {
                StorageOrigin::CountedObject
            }
            HirExprKind::Lambda(_) | HirExprKind::Closure(_) => StorageOrigin::Environment,
            HirExprKind::NewArray(_) => StorageOrigin::ZeroedBuffer,
            HirExprKind::ArrayInit(elements) => StorageOrigin::ArrayLiteral(elements),
            HirExprKind::HeapArrayInit { elements, .. } => StorageOrigin::ArrayLiteral(elements),
            HirExprKind::ArrayRepeat { .. } => StorageOrigin::ArrayRepeat,
            HirExprKind::ArrayConcat { .. } => StorageOrigin::ArrayConcat,
            HirExprKind::StringConcat { .. } => StorageOrigin::StringConcat,
            HirExprKind::Call(call) => StorageOrigin::Call(call),
            HirExprKind::Await(_) | HirExprKind::AwaitTimeout(_) => StorageOrigin::Awaited,
            HirExprKind::Spawn(_)
            | HirExprKind::AsyncBlock(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_) => StorageOrigin::Launch,
            HirExprKind::StructInit(_) => StorageOrigin::StructLiteral,
            HirExprKind::EnumCtor { .. } => StorageOrigin::EnumLiteral,
            HirExprKind::TupleInit(_) => StorageOrigin::TupleLiteral,
            HirExprKind::Block(block) => StorageOrigin::Block(block),
            HirExprKind::Ternary(_)
            | HirExprKind::Match(_)
            | HirExprKind::MatchType(_)
            | HirExprKind::NullCoalesce(_) => StorageOrigin::Branch,
            HirExprKind::Cast(_) => StorageOrigin::Cast,
            HirExprKind::NullLiteral => StorageOrigin::Null,
            HirExprKind::StringLiteral(_) => StorageOrigin::StringLiteral,
            HirExprKind::Local(local) => StorageOrigin::LocalRead(*local),
            HirExprKind::Param(param) => StorageOrigin::ParamRead(*param),
            HirExprKind::Global(_)
            | HirExprKind::Field(_)
            | HirExprKind::SafeField(_)
            | HirExprKind::Index(_)
            | HirExprKind::ScopedPath { .. }
            | HirExprKind::SelfExpr
            | HirExprKind::TupleAccess { .. }
            | HirExprKind::Deref(_)
            | HirExprKind::AddrOf(_)
            | HirExprKind::TryUnwrapShared(_)
            | HirExprKind::Downgrade(_)
            | HirExprKind::UpgradeWeak(_)
            | HirExprKind::FnValue(_)
            | HirExprKind::EnvCapture(_) => StorageOrigin::OtherRead,
            HirExprKind::IntLiteral(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::ArrayLen(_)
            | HirExprKind::ArithBinary(_)
            | HirExprKind::CmpBinary(_)
            | HirExprKind::LogicBinary(_)
            | HirExprKind::BitBinary(_)
            | HirExprKind::RangeBinary(_)
            | HirExprKind::Unary(_)
            | HirExprKind::Assign(_)
            | HirExprKind::Compound(_)
            | HirExprKind::IncDec(_)
            | HirExprKind::RefcountInc { .. }
            | HirExprKind::RefcountDec { .. }
            | HirExprKind::WeakDec(_)
            | HirExprKind::LayoutQuery(_)
            | HirExprKind::TypeCheck(_)
            | HirExprKind::HandleIsDone(_)
            | HirExprKind::HandleIsAlive(_)
            | HirExprKind::Prefetch(_)
            | HirExprKind::Error => StorageOrigin::NoStorage,
        }
    }
}
