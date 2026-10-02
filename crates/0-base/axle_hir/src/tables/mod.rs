//! Static lookup tables over HIR domains — the `BuiltinId` → name table,
//! the primitive-type method table, and the libm-symbol → `@llvm` intrinsic
//! table. Pure data, read across the sema/codegen boundary; kept apart from
//! the HIR model and its walks.

pub mod builtin_properties;
pub mod builtins;
pub mod intrinsics;
pub mod primitive_methods;
