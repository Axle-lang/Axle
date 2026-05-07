//! Catalogue of runtime-helper attributes (the `axle_*` symbols emitted
//! by `runtime_call.rs`).
//!
//! Today the legacy `hir_codegen::runtime_call` hardcodes `nounwind` /
//! `noreturn` / `noalias-return` per call site. P1.4 migrates that to a
//! single table here keyed by ABI symbol, and extends it with
//! `memory(...)`, `willreturn`, `mustprogress`, `nofree`, `nosync`
//! (audit 3.2.12-20).
