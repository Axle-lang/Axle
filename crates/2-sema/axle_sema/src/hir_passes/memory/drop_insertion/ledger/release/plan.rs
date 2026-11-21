//! The release a backing owes, as the ledger files it.
//!
//! Entry: filed where the allocation is declared, through the one door in
//! [`super`]. Exit: read back at the emit site, which never re-derives it from
//! the binding's type.

use axle_hir::TypeId;

use crate::hir_analyses::alloc_routing::ArrayBufferDrop;
use crate::hir_passes::memory::drop_insertion::program::closure_env::ClosureEnvDrop;

/// The release a backing owes, decided where its allocation is declared.
///
/// Filing the plan at the declaration is what keeps the free synchronised with
/// the alloc: the tier, the header offset and the field layout are properties
/// of *how the storage was obtained*, and a consumer that re-derived them from
/// the binding's type at emit time could disagree with what was allocated.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::hir_passes::memory::drop_insertion) enum ReleasePlan {
    /// The container that owns this storage releases it — a field or element
    /// projection parked in a local. Nothing in this scope emits a release,
    /// and the filing is what makes a second name reaching the same storage
    /// get [`Claim::Held`] instead of registering its own free.
    Container,
    /// A headerless heap array buffer (`T[N](v)` / `new T[n]`) —
    /// `DropArray`, freed at the tier and offset the allocation determined.
    Buffer(ArrayBufferDrop),
    /// A heap closure environment — `DropClosureEnv`, releasing each co-owned
    /// `Shared<T>` field named in the layout before the buffer.
    ClosureEnv(ClosureEnvDrop),
    /// A stack-promoted class value with a destructor — `StackDtor`. No
    /// allocation to free; the frame reclaims the storage.
    StackDtor(TypeId),
    /// The shape `emit_dec` reads off the binding's type: a dynamic `T[]`
    /// (`FreeArray`), a `Weak<T>` (`WeakDec`), a handle class
    /// (`CloseStdlibHandle`), an owning enum (`DropEnumPayload`), an owned
    /// object (`DropOwnedObject`), the struct elements of a `T[N]` in the
    /// frame (one `StackDtor` per slot).
    ByType,
    /// The value a field store displaces, released right before that store
    /// (`field_store`). Emitted where it is decided, so no scope exit reads it.
    BeforeFieldStore,
}

impl ReleasePlan {
    /// The tier-aware buffer plan of a [`ReleasePlan::Buffer`], `None` for every
    /// other shape.
    pub(in crate::hir_passes::memory::drop_insertion) fn as_buffer(
        &self,
    ) -> Option<ArrayBufferDrop> {
        match self {
            ReleasePlan::Buffer(plan) => Some(*plan),
            _ => None,
        }
    }

    /// The env-teardown layout of a [`ReleasePlan::ClosureEnv`], cloned so the
    /// emit site can keep mutating the walker while it builds the statement.
    pub(in crate::hir_passes::memory::drop_insertion) fn as_closure_env(
        &self,
    ) -> Option<ClosureEnvDrop> {
        match self {
            ReleasePlan::ClosureEnv(layout) => Some(layout.clone()),
            _ => None,
        }
    }

    /// The class of a [`ReleasePlan::StackDtor`], `None` for every other shape.
    pub(in crate::hir_passes::memory::drop_insertion) fn as_stack_dtor(&self) -> Option<TypeId> {
        match self {
            ReleasePlan::StackDtor(class) => Some(*class),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLASS: TypeId = TypeId(4);

    #[test]
    fn test_plan_projection_answers_only_its_own_shape() {
        let dtor = ReleasePlan::StackDtor(CLASS);

        assert_eq!(dtor.as_stack_dtor(), Some(CLASS));
        assert_eq!(dtor.as_buffer(), None);
        assert_eq!(dtor.as_closure_env(), None);
    }

    #[test]
    fn test_plan_projection_refuses_shapes_that_carry_no_payload() {
        for plan in [
            ReleasePlan::Container,
            ReleasePlan::ByType,
            ReleasePlan::BeforeFieldStore,
        ] {
            assert_eq!(plan.as_stack_dtor(), None);
            assert_eq!(plan.as_buffer(), None);
            assert_eq!(plan.as_closure_env(), None);
        }
    }
}
