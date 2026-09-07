//! HIR pattern representation.
//!
//! `axle_sema` converts AST patterns to `HirPattern` during match
//! lowering; codegen matches on `HirPattern` directly without
//! depending on `axle_ast::Pattern`. Variant, or, range, struct, and
//! string patterns are first-class variants codegen lowers. The shapes
//! codegen cannot match — a float literal and a binding inside an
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
    /// `"start"` — a string literal scrutinee, compared by **content**.
    /// `value` is the interned id, the same `StringId` a
    /// [`HirExprKind::StringLiteral`](crate::expr::HirExprKind) carries,
    /// so codegen materialises the literal through the one path that
    /// already emits a static string global.
    ///
    /// `scrutinee_nullable` is stamped by sema from the scrutinee's
    /// type, and is the reason this is a struct variant rather than a
    /// bare `StringLiteral(StringId)`. Codegen's `pattern_matches`
    /// receives the scrutinee as an untyped value; for a sub-pattern
    /// nested in a struct field it has no way to recover the field's
    /// type at all. Content equality goes through `__stringEquals`,
    /// which dereferences both operands immediately — so whether a null
    /// guard is required is a fact about the *type*, and it is sema's
    /// to decide (CONV-001).
    StringLiteral {
        value: crate::ids::StringId,
        scrutinee_nullable: bool,
    },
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
    ///
    /// `scrutinee_nullable` carries the same fact, for the same reason,
    /// as [`Self::StringLiteral`]'s field of that name: a `string` const
    /// compares by content through `__stringEquals`, which dereferences
    /// the **scrutinee**, and the const's own type says nothing about
    /// whether the scrutinee can be absent. Only sema holds that
    /// (CONV-001). `false` for every non-`string` const, where the
    /// comparison is one `icmp eq` and dereferences nothing.
    ConstEq {
        value: Box<HirExpr>,
        scrutinee_nullable: bool,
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
    ///
    /// A payload position holds a `LocalId`, never a nested pattern: a
    /// variant arm is refutable on its tag alone. `match_expr`'s
    /// exhaustiveness proof (`collect_covered_variants`) counts a variant
    /// covered by its index without reading `bindings`, and that is sound
    /// only while this field cannot hold a refutable sub-pattern — widening
    /// it to a `HirPattern` moves the coverage proof with it.
    EnumVariant {
        enum_ty: crate::ids::TypeId,
        variant_index: u32,
        discriminant: i64,
        bindings: Vec<(u32, LocalId)>,
    },
    /// A pattern shape sema recognised structurally but codegen cannot
    /// match — a float literal, or a binding inside an or-pattern
    /// (`Some(x) | None`, rejected because the sibling branches leave
    /// the local uninitialised). The embedded string describes the
    /// specific feature for diagnostics.
    Unsupported(String),
}

impl HirPattern {
    /// `true` for patterns that match regardless of the scrutinee
    /// (`_`, bare name, …). Used by `match_expr` completeness checks.
    pub fn matches_any(&self) -> bool {
        matches!(self, HirPattern::Wildcard | HirPattern::Binding(_))
    }
}
