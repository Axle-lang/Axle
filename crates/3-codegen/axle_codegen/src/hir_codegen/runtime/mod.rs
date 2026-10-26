//! Runtime helper machinery.
//!
//! * `call_builder.rs` — the `RuntimeCall` builder + `emit_panic_msg`
//!   + `emit_runtime_guard`.
//! * `returned.rs` — a runtime call's value read at the kind its site
//!   expects, refused with a diagnostic naming the symbol.
//! * `synchronized.rs` — `synchronized` mutex lock/unlock with
//!   `Cleanup::MutexUnlock` registration.

pub mod call_builder;
pub mod returned;
pub mod synchronized;
