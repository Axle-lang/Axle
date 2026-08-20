//! HIR pattern representation.
//!
//! `axle_sema` converts AST patterns to `HirPattern` during match
//! lowering; codegen matches on `HirPattern` directly without
//! depending on `axle_ast::Pattern`. Variant, or, range, and struct
//! patterns are first-class variants codegen lowers. The shapes codegen
//! cannot match — float / string literals and a binding inside an
//! or-pattern — land as [`HirPattern::Unsupported`] so the codegen path
//! surfaces `CodegenError::Unsupported` instead of silently evaluating
//! to `false`.

use crate::expr::HirExpr;
use crate::ids::LocalId;

/// A pattern that appears as the left-hand side of a match arm.
///
/// `PartialEq` is intentionally not derived: the `IntRange` variant
/// carries `HirExpr` bounds and `HirExpr` does not have structural
/// equality (calls / allocations carry effect-bearing payloads that
/// don't compare meaningfully). Test sites that need to inspect a
/// pattern use `matches!(...)` against the kind discriminator.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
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
    IntLiteral(i128),
    BoolLiteral(bool),
    CharLiteral(char),
    /// `null` — matches a null pointer scrutinee. Lowered as
    /// `is_null scrutinee` so any pointer-shaped value works.
    NullLiteral,
    /// `lo..hi` (exclusive) or `lo..=hi` (inclusive) over integers.
    /// Lowered to a `(scrut >= lo) && (scrut <[=] hi)` chain. Both
    /// bounds are arbitrary HIR expressions — sema accepts integer
    /// literals, named constants, locals, etc. Codegen evaluates
    /// each bound at the match site; LLVM folds away the literal
    /// case at -O1+.
    IntRange {
        lo: Box<HirExpr>,
        hi: Box<HirExpr>,
        inclusive: bool,
    },
    /// `CONST` — a pattern identifier that resolved to a `const`
    /// (local, param, or global) rather than introducing a binding.
    /// Matches when the scrutinee equals the constant's value. `value`
    /// is the resolved constant reference (a `Local` / `Param` /
    /// `Global` HIR expression); codegen evaluates it at the match site
    /// and emits an `icmp eq` against the scrutinee — the runtime mirror
    /// of the `c == CONST` test the source `if`-chain spelled out.
    ConstEq {
        value: Box<HirExpr>,
    },
    /// `pat1 | pat2 | …` — matches when any sub-pattern matches.
    /// Each sub-pattern is lowered independently; codegen folds them
    /// with `or`. A branch that binds anything (a root binding or one
    /// nested in a variant / struct sub-pattern) is rejected during
    /// lowering — the sibling branches would leave that local
    /// uninitialised — so a binding-bearing or lowers to `Unsupported`.
    Or(Vec<HirPattern>),
    /// `Point { x: 0, y: _ }` — destructure a class / struct
    /// scrutinee. `class_id` identifies the type sema resolved (a
    /// `HirTypeDef::Class` or `Struct` slot). Each entry pairs a
    /// field's layout index with the sub-pattern that has to match
    /// the loaded field value. Codegen GEPs each listed field,
    /// recurses into the sub-pattern, and ANDs the booleans.
    /// Missing fields are implicit `Wildcard` — they don't
    /// constrain the match.
    Struct {
        class_id: crate::ids::TypeId,
        fields: Vec<(u32, HirPattern)>,
    },
    /// `Color::Red` / `Some(x)` — match an enum variant. `discriminant`
    /// is the stamped tag value codegen compares the scrutinee's tag
    /// against; `variant_index` is the variant's position in the enum.
    /// `bindings` pairs a payload field index with the fresh local it
    /// binds — empty for a nullary variant. On a tag match codegen
    /// GEP/bitcast/loads each bound payload field into its local.
    EnumVariant {
        enum_ty: crate::ids::TypeId,
        variant_index: u32,
        discriminant: i64,
        bindings: Vec<(u32, LocalId)>,
    },
    /// A pattern shape sema recognised structurally but codegen cannot
    /// match — a float / string literal, or a binding inside an
    /// or-pattern (`Some(x) | None`, rejected because the sibling
    /// branches leave the local uninitialised). The embedded string
    /// describes the specific feature for diagnostics.
    Unsupported(String),
}

impl HirPattern {
    /// `true` for patterns that match regardless of the scrutinee
    /// (`_`, bare name, …). Used by `match_expr` completeness checks.
    pub fn matches_any(&self) -> bool {
        matches!(self, HirPattern::Wildcard | HirPattern::Binding(_))
    }
}
