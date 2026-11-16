//! HIR function declaration ([`declare()`], signature only, once per
//! `HirFunction`) and body emission ([`emit_body()`], which falls back to
//! [`return_policy::emit_default_return`] when the body leaves its block open).

mod arena_scope;
mod bind_params;
mod declare;
mod emit_body;
mod main_prologue;
pub(in crate::hir_codegen) mod prof_hooks;
mod return_policy;

// `arena_scope` has no re-export: its helpers are `ProgramCodegen` methods.
pub(super) use declare::declare;
pub(super) use emit_body::emit_body;
pub(super) use return_policy::signature_return_type;

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
