//! What an expression allocates where it is written, read off its shape by
//! every pass that must tell a fresh buffer from one that already existed.

use crate::expr::{HirExpr, HirExprKind, StorageOrigin};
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
    /// back storage that already existed. A stack, arena or counted object is
    /// not a shape here: it is reclaimed or released by another plan.
    pub fn allocation_shape(&self) -> Option<AllocationShape> {
        match self.storage_origin() {
            StorageOrigin::Object(_) => Some(AllocationShape::Object),
            StorageOrigin::ZeroedBuffer
            | StorageOrigin::ArrayLiteral(_)
            | StorageOrigin::ArrayRepeat => Some(AllocationShape::ArrayBuffer),
            StorageOrigin::ArrayConcat => Some(AllocationShape::ArrayConcat),
            StorageOrigin::StringConcat => Some(AllocationShape::StringConcat),
            StorageOrigin::FrameObject
            | StorageOrigin::SharedObject
            | StorageOrigin::ShareOfOwned
            | StorageOrigin::Environment
            | StorageOrigin::Call(_)
            | StorageOrigin::Awaited
            | StorageOrigin::Launch
            | StorageOrigin::StructLiteral(_)
            | StorageOrigin::EnumLiteral(_)
            | StorageOrigin::TupleLiteral
            | StorageOrigin::Block(_)
            | StorageOrigin::Branch
            | StorageOrigin::Cast
            | StorageOrigin::Null
            | StorageOrigin::StringLiteral
            | StorageOrigin::LocalRead(_)
            | StorageOrigin::ParamRead(_)
            | StorageOrigin::OtherRead
            | StorageOrigin::NoStorage => None,
        }
    }
}
