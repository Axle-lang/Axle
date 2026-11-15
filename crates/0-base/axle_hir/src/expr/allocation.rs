//! What an expression allocates where it is written — the one enumeration of the
//! `HirExprKind` variants that mint storage.
//!
//! Read-only classification: the questions "is this a fresh array", "is this a
//! fresh owner" and "is this a distinct buffer" read [`HirExpr::allocation_shape`]
//! and differ only in which shapes they accept. The match names every variant,
//! so a kind that starts minting storage has to be classified here before the
//! workspace compiles.

use crate::expr::{HirExpr, HirExprKind};
use crate::HirAllocStrategy;

/// What an expression allocates where it is written — see
/// [`HirExpr::allocation_shape`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AllocationShape {
    /// A single owned object (`new T(..)`).
    Object,
    /// A new array buffer built from nothing: `new T[n]`, a literal, a repeat.
    ArrayBuffer,
    /// A new array buffer copied from other arrays (`[...a, b]`, `a + b`).
    ArrayConcat,
    /// A new `string` buffer copied from other strings.
    StringConcat,
}

impl HirExpr {
    /// `true` when `self`, past any cast, is an expression that allocates a new
    /// array buffer where it is written: `new T[n]`, an array literal, a
    /// repeat. A name, a call or a field read is not — it may be a buffer that
    /// already existed.
    pub fn is_array_allocation(&self) -> bool {
        self.peel_casts().allocation_shape() == Some(AllocationShape::ArrayBuffer)
    }

    /// `true` when `self` bumps arena storage where it is written, by the tier
    /// stamped on it: an `ArenaAlloc` object, or a `new T[n]` that
    /// `alloc_routing` routed [`HirAllocStrategy::ArenaBump`]. Neither is ever
    /// released; the rewind reclaims both.
    ///
    /// The stamp is the answer only once `alloc_routing` has run. A reader that
    /// runs ahead of it asks the buffer's verdict instead
    /// ([`crate::HirNewArray::lives_in_arena`]).
    pub fn allocates_in_arena(&self) -> bool {
        let routed_array = matches!(
            &self.kind,
            HirExprKind::NewArray(array) if array.strategy == HirAllocStrategy::ArenaBump
        );
        routed_array || matches!(self.kind, HirExprKind::ArenaAlloc(_))
    }

    /// What `self` allocates where it is written, or `None` for an expression
    /// that allocates nothing — a name, a call and a field read may all hand
    /// back storage that already existed.
    pub fn allocation_shape(&self) -> Option<AllocationShape> {
        match self.kind {
            HirExprKind::HeapAlloc(_) => Some(AllocationShape::Object),
            HirExprKind::NewArray(_)
            | HirExprKind::ArrayInit(_)
            | HirExprKind::HeapArrayInit { .. }
            | HirExprKind::ArrayRepeat { .. } => Some(AllocationShape::ArrayBuffer),
            HirExprKind::ArrayConcat { .. } => Some(AllocationShape::ArrayConcat),
            HirExprKind::StringConcat { .. } => Some(AllocationShape::StringConcat),
            HirExprKind::Call(_)
            | HirExprKind::StackAlloc(_)
            | HirExprKind::SharedAlloc(_)
            | HirExprKind::ArenaAlloc(_)
            | HirExprKind::Await(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::Spawn(_)
            | HirExprKind::IntLiteral(_)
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
            | HirExprKind::EnumCtor { .. }
            | HirExprKind::SelfExpr
            | HirExprKind::ArithBinary(_)
            | HirExprKind::CmpBinary(_)
            | HirExprKind::LogicBinary(_)
            | HirExprKind::BitBinary(_)
            | HirExprKind::RangeBinary(_)
            | HirExprKind::Unary(_)
            | HirExprKind::StructInit(_)
            | HirExprKind::TupleInit(_)
            | HirExprKind::TupleAccess { .. }
            | HirExprKind::Block(_)
            | HirExprKind::Ternary(_)
            | HirExprKind::Match(_)
            | HirExprKind::MatchType(_)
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
            | HirExprKind::AsyncBlock(_)
            | HirExprKind::HandleIsDone(_)
            | HirExprKind::HandleIsAlive(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_)
            | HirExprKind::Lambda(_)
            | HirExprKind::FnValue(_)
            | HirExprKind::Closure(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Prefetch(_)
            | HirExprKind::Error => None,
        }
    }
}
