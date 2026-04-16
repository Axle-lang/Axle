//! Pass 2: Type resolution — one module per ExpressionKind theme.
//!
//! Each submodule hosts the `impl crate::Analyzer` block that handles a
//! single expression theme (literals, binary arithmetic, comparisons, ...).
//! The top-level dispatcher in `analyzer/type_infer.rs` matches on
//! `ExpressionKind` and delegates to the appropriate helper — keeping the
//! dispatch exhaustive and concentrated in one place.
//!
//! This layout mirrors §6.1 of the rearchitecture audit
//! (`.claude/audit/AXLE_SEMA_CODEGEN_REARCHITECTURE.md`): one theme = one
//! file, trivially unit-testable in isolation.

pub mod expr_literals;
pub mod expr_identifier;
pub mod expr_binary_arith;
pub mod expr_binary_cmp;
pub mod expr_binary_logic;
pub mod expr_binary_bitwise;
pub mod expr_binary_range;
pub mod expr_string_concat;
pub mod expr_field_access;
pub mod expr_index_access;
pub mod expr_unary;
pub mod expr_ternary;
pub mod expr_array_init;
pub mod expr_malloc;
pub mod expr_match;
pub mod expr_assignment;
pub mod expr_call;
pub mod expr_method_call;
pub mod expr_new;
