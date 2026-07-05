//! Centralised LLVM attribute attachment API.
//!
//! All attribute attachments funnel through [`api`] — without it the
//! same `kind_id` lookup + `create_enum_attribute` + `add_attribute`
//! dance would be duplicated across `inline_hint`, the three
//! `optimization/param_attrs/*` modules, `optimization/fn_attrs`,
//! `optimization/runtime_attrs`, and ad-hoc spots like
//! `functions/declare::apply_nounwind_if_pure`.
//!
//! Entry points:
//!   - [`api::add_fn_enum`]              — function enum attr.
//!   - [`api::add_fn_string`]            — function string attr.
//!   - [`api::add_fn_allocsize`]         — function `allocsize(...)` attr.
//!   - [`api::add_fn_memory_effect`]     — function typed `memory(...)` attr.
//!   - [`api::add_param_enum`]           — per-param enum attr.
//!   - [`api::add_return_enum`]          — return-position enum attr.
//!
//! Each API entry runs `debug_assert!(kind != 0, "unknown LLVM
//! attribute: {name}")` so a typo or LLVM-version mismatch fails
//! loudly in CI / debug builds. Release builds keep the silent
//! skip — the user's program stays valid, just without the hint.

pub mod api;
pub mod names;
