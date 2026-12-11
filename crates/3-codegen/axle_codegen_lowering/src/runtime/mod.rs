//! Runtime helper machinery.
//!
//! * `call_builder.rs` — the `RuntimeCall` builder + `emit_panic_msg`
//!   + `emit_runtime_guard`.
//! * `returned.rs` — a runtime call's value read at the kind its site
//!   expects, refused with a diagnostic naming the symbol.

pub(crate) mod call_builder;
pub(crate) mod returned;
