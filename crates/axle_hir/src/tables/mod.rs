//! Static lookup tables over HIR domains — the `BuiltinId` → name table
//! and the primitive-type method table. Pure data, read across the
//! sema/codegen boundary; kept apart from the HIR model and its walks.

pub mod builtin_properties;
pub mod builtins;
pub mod primitive_methods;
