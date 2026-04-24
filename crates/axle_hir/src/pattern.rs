//! HIR pattern representation.
//!
//! Audit C4 / BUG-CG-18 / Spec §10.2: `axle_codegen` must have zero
//! dependency on `axle_ast`, but `HirMatchArm.pattern` used to hold
//! a raw `axle_ast::Pattern` — forcing codegen to import the AST
//! pattern module just to dispatch on match arms.
//!
//! [`HirPattern`] is the HIR-local replacement. `axle_sema` converts
//! AST patterns to `HirPattern` during match lowering (see
//! `hir_builder::expr::match_expr::convert_pattern`); codegen
//! matches on `HirPattern` directly without touching the AST.
//!
//! Patterns that the old codegen silently dropped (variant, or,
//! range, string literals) now map to [`HirPattern::Unsupported`]
//! so codegen can surface `CodegenError::Unsupported` instead of
//! quietly evaluating to `false` on every comparison.

use crate::ids::LocalId;

/// A pattern that appears as the left-hand side of a match arm.
#[derive(Debug, Clone, PartialEq)]
pub enum HirPattern {
    /// `_` — matches anything, binds nothing.
    Wildcard,
    /// `name` — matches anything, binds the scrutinee to the local
    /// `LocalId` in the arm body. Sema allocates the id and pushes
    /// an entry into `ctx.current_locals`, so codegen can address
    /// the slot via `cg.locals[local.0]` at emit time (audit §3.9 /
    /// BUG-CG-27 prerequisite).
    Binding(LocalId),
    /// An integer / bool / char literal scrutinee. Lowered to an
    /// `icmp eq` against the scrutinee value.
    IntLiteral(i64),
    BoolLiteral(bool),
    CharLiteral(char),
    /// Any pattern shape that sema recognised structurally but codegen
    /// cannot yet match — variant destructuring, range, or-patterns,
    /// float / string literals. The embedded string describes the
    /// specific feature for diagnostics.
    Unsupported(&'static str),
}

impl HirPattern {
    /// `true` for patterns that match regardless of the scrutinee
    /// (`_`, bare name, …). Used by `match_expr` completeness checks.
    pub fn matches_any(&self) -> bool {
        matches!(self, HirPattern::Wildcard | HirPattern::Binding(_))
    }
}
