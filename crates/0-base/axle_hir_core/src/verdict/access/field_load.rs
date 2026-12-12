//! How a field read reaches its receiver's storage, and what a load that
//! materialises a pointer may state about it.

use crate::ids::TypeId;

/// How a field read reaches its receiver's storage.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum FieldReceiverStorage {
    /// The receiver is lowered as a value, and spilled when it is an
    /// aggregate. Always correct; the only answer for a class receiver, whose
    /// value is the pointer the field is addressed through.
    #[default]
    Value,
    /// The receiver is a struct stored inline in an array element — `arr[i]`,
    /// or a struct field chain rooted at one. The field is addressed in the
    /// array's own storage rather than through a copy of the whole element.
    InlineArrayElement,
}

/// LLVM attribute summary for a memory load that materialises a
/// pointer-typed value. The fields mirror the LLVM `!nonnull` and
/// `!dereferenceable` load metadata.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LoadAbiAttrs {
    /// The loaded pointer is statically non-null (`HeapOwned` /
    /// `HeapShared` / `HeapWeak` / `Borrow` / `ArenaRef`, never
    /// `Nullable<T>`). Codegen stamps `!nonnull` when set.
    pub nonnull: bool,
    /// When `Some(class)`, the loaded pointer addresses a live,
    /// statically-sized user class — an `own` / `shared` / `borrow` /
    /// `arenaref` field (never `weak`, whose payload may be freed).
    /// Codegen projects the class's `abi_size` off its own layout
    /// oracle and stamps `!dereferenceable(N)`; the *size* stays in
    /// codegen (the authoritative `TargetData`), so sema and codegen
    /// cannot drift on an over-stated `N` (an over-stated N would be a
    /// UB speculative read). `#[serde(default)]` keeps pre-field
    /// `stdlib_meta.bin` blobs loadable.
    #[serde(default)]
    pub dereferenceable: Option<TypeId>,
}
