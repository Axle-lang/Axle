//! Centralised LLVM attribute attachment API.
//!
//! Before the codegen-audit refactor (Phase A) the same `kind_id`
//! lookup + `create_enum_attribute` + `add_attribute` dance was
//! duplicated across **seven** modules:
//! `inline_hint.rs`, `param_attrs.rs` (legacy), `optimization/llvm_attrs.rs`
//! (the dormant centraliser), `optimization/fn_attrs.rs`,
//! `optimization/param_attrs/{aliasing,nullness}.rs`,
//! `optimization/runtime_attrs.rs`, plus an inline pattern in
//! `functions/declare.rs::apply_nounwind_if_pure`.
//!
//! Today every attribute attachment funnels through [`api`]:
//!   - [`api::add_fn_enum`]              — function enum attr.
//!   - [`api::add_fn_string`]            — function string attr.
//!   - [`api::add_param_enum`]           — per-param enum attr.
//!   - [`api::add_param_dereferenceable`]— per-param `dereferenceable(N)`.
//!   - [`api::add_return_enum`]          — return-position enum attr.
//!   - [`api::add_call_enum`]            — per-call-site enum attr.
//!
//! Each API entry runs `debug_assert!(kind != 0, "unknown LLVM
//! attribute: {name}")` so a typo or LLVM-version mismatch fails
//! loudly in CI / debug builds. Release builds keep the silent
//! skip — the user's program stays valid, just without the hint.

pub mod api;
pub mod names;
