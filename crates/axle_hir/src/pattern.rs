//! HIR pattern representation.
//!
//! `axle_sema` converts AST patterns to `HirPattern` during match
//! lowering; codegen matches on `HirPattern` directly without
//! depending on `axle_ast::Pattern`. Patterns that codegen cannot
//! yet match (variant, or, range, string literals) land as
//! [`HirPattern::Unsupported`] so the codegen path surfaces
//! `CodegenError::Unsupported` instead of silently evaluating to
//! `false`.

use crate::ids::LocalId;

/// A pattern that appears as the left-hand side of a match arm.
#[derive(Debug, Clone, PartialEq)]
pub enum HirPattern {
    /// `_` — matches anything, binds nothing.
    Wildcard,
    /// `name` — matches anything, binds the scrutinee to the local
    /// `LocalId` in the arm body. Sema allocates the id and pushes
    /// an entry into `ctx.current_locals` so codegen can address the
    /// slot via `cg.locals[local.0]` at emit time.
    Binding(LocalId),
    /// An integer / bool / char literal scrutinee. Lowered to an
    /// `icmp eq` against the scrutinee value.
    IntLiteral(i64),
    BoolLiteral(bool),
    CharLiteral(char),
    /// `lo..hi` (exclusive) or `lo..=hi` (inclusive) over integers.
    /// Lowered to a `(scrut >= lo) && (scrut <[=] hi)` chain. Both
    /// bounds must be const-foldable integers — patterns over
    /// arbitrary expressions still surface as `Unsupported`.
    IntRange {
        lo: i64,
        hi: i64,
        inclusive: bool,
    },
    /// `pat1 | pat2 | …` — matches when any sub-pattern matches.
    /// Each sub-pattern is lowered independently; codegen folds them
    /// with `or`. Bindings inside an or-pattern aren't supported yet
    /// (each branch would need to bind the same names) — they
    /// surface as `Unsupported` from the sub-pattern.
    Or(Vec<HirPattern>),
    /// Any pattern shape that sema recognised structurally but codegen
    /// cannot yet match — variant destructuring, float / string
    /// literals, ranges with non-literal bounds, or bindings inside
    /// an or-pattern. The embedded string describes the specific
    /// feature for diagnostics.
    Unsupported(&'static str),
}

impl HirPattern {
    /// `true` for patterns that match regardless of the scrutinee
    /// (`_`, bare name, …). Used by `match_expr` completeness checks.
    pub fn matches_any(&self) -> bool {
        matches!(self, HirPattern::Wildcard | HirPattern::Binding(_))
    }
}
