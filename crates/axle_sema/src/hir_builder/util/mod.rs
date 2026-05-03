//! Cross-pass HIR helpers shared by multiple lowering / analysis
//! modules. Anything in here is `pub(crate)`-scoped so the public
//! surface of `hir_builder` stays unchanged.

pub(crate) mod root_binding;
