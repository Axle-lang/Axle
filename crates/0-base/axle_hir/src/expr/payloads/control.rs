//! Control-flow payloads: conditionals, `match`, `match type`, null coalescing and shared unwrap.

use axle_diagnostics::Span;
use axle_hir_core::ids::LocalId;
use axle_hir_core::ty::HirType;

use crate::expr::{ControlFlowRef, HirExpr, HirExprKind};
use crate::pattern::HirPattern;

/// `lhs ?? rhs` payload. Lowered by codegen with single evaluation
/// of `lhs` (the result feeds both the null check and the
/// non-null path).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirNullCoalesce {
    pub lhs: Box<HirExpr>,
    pub rhs: Box<HirExpr>,
    /// Sema-stamped: when `true`, `rhs` is provably side-effect-free and
    /// non-trapping, so codegen emits a branchless `select present, lhs,
    /// rhs` instead of a `cond-br` + phi diamond. Stamped by
    /// `hir_passes::peephole`; codegen reads it, never re-derives it
    /// (CONV-001). `#[serde(default)]` keeps prebuilt stdlib metadata
    /// blobs (written before the field existed) loadable.
    #[serde(default)]
    pub branchless: bool,
}

/// Payload of a `Ternary` expression — a condition plus two equal-typed
/// branches. An `if` in value position lowers to `Ternary`, so this is
/// the single carrier of every conditional value.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirConditional {
    pub cond: Box<HirExpr>,
    pub then_expr: Box<HirExpr>,
    pub else_expr: Box<HirExpr>,
}

/// `match scrutinee { arms… }` payload.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirMatch {
    pub scrutinee: Box<HirExpr>,
    pub arms: Vec<HirMatchArm>,
}

impl HirMatch {
    /// The local this `match` scrutinises, when the scrutinee is that local and
    /// nothing else — the one shape in which every binder of every arm is known
    /// to project a named binding's storage.
    pub fn scrutinised_local(&self) -> Option<LocalId> {
        if let HirExprKind::Local(local) = &self.scrutinee.kind {
            Some(*local)
        } else {
            None
        }
    }
}

/// `match type <scrutinee> { Pattern => body, … }` payload — a
/// compile-time type switch. Resolved entirely by sema and **never**
/// reaches codegen: where the scrutinee is concrete it folds to the
/// chosen arm at lowering; in a generic body it survives as this node
/// until instantiation, where `BodySubstituter` substitutes
/// `scrutinee_ty`, selects the matching arm, and replaces the node with
/// that arm's body.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirMatchType {
    pub scrutinee_ty: HirType,
    pub arms: Vec<HirMatchTypeArm>,
}

/// One arm of a [`HirMatchType`]. When `unsupported` is `Some(msg)` the
/// arm is an `unsupported "msg"` branch: selecting it (concretely or at a
/// generic instantiation) is a compile-time rejection carrying `msg`, and
/// `body` is an `HirExprKind::Error` placeholder.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirMatchTypeArm {
    pub pattern: HirMatchTypePattern,
    pub body: HirExpr,
    /// `Some(msg)` ⇔ this is an `unsupported "msg"` arm. `#[serde(default)]`
    /// keeps older `stdlib_meta.bin` blobs (which predate the field)
    /// deserialisable.
    #[serde(default)]
    pub unsupported: Option<String>,
}

/// Left side of a `match type` arm.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub enum HirMatchTypePattern {
    /// Exact type — matches when the (substituted) scrutinee equals it.
    Exact(HirType),
    /// A `|`-separated alternation (`i8 | i16 | i32`), two or more types.
    AnyOf(Vec<HirType>),
    /// `_` — the catch-all.
    Wildcard,
}

/// One arm of a `match` expression. The `pattern` field uses
/// [`crate::pattern::HirPattern`] — the AST pattern is already
/// lowered to HIR by `axle_sema_lowering::hir_builder::expr::match_expr`
/// so codegen never touches `axle_ast::pattern::Pattern`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirMatchArm {
    pub pattern: HirPattern,
    pub guard: Option<HirExpr>,
    pub body: HirExpr,
    pub span: Span,
}

impl HirExpr {
    /// The arms of a choice whose value each of them can end on its own:
    /// `return c ? a : b;` says the same as one `return` per arm.
    ///
    /// Not a `match` an arm of which hands out what its pattern bound
    /// (`Full(node) => node`). As the value of the arm it takes the payload out of its
    /// enum; taken by a statement, it is a payload the enum still owns.
    pub fn arms_that_end_apart(&self) -> Option<Vec<&HirExpr>> {
        match self.as_control_flow()? {
            ControlFlowRef::Ternary(choice) => Some(vec![&choice.then_expr, &choice.else_expr]),
            ControlFlowRef::Match(matched) => {
                let hands_out = matched
                    .arms
                    .iter()
                    .any(HirMatchArm::hands_out_what_it_bound);
                let bodies = matched.arms.iter().map(|arm| &arm.body);
                (!hands_out).then(|| bodies.collect())
            }
            ControlFlowRef::Block(_)
            | ControlFlowRef::NullCoalesce(_)
            | ControlFlowRef::MatchType(_) => None,
        }
    }
}

impl HirMatchArm {
    /// Whether the value of this arm is, or lies in, a payload its pattern bound.
    fn hands_out_what_it_bound(&self) -> bool {
        let bound = self.pattern.bound_locals();

        self.body
            .value_leaves_through_casts()
            .into_iter()
            .filter_map(|value| value.root_binding()?.local())
            .any(|local| bound.contains(&local))
    }

    /// The payload binder this arm yields as it is: `node` in
    /// `Got::Full(node) => node`.
    pub fn yielded_binder(&self) -> Option<LocalId> {
        let yielded = self.body.peel_transparent().peel_to_local()?;
        match &self.pattern {
            HirPattern::EnumVariant { bindings, .. } => bindings
                .iter()
                .any(|(_, binder)| *binder == yielded)
                .then_some(yielded),
            HirPattern::Wildcard
            | HirPattern::Binding(_)
            | HirPattern::IntLiteral(_)
            | HirPattern::BoolLiteral(_)
            | HirPattern::CharLiteral(_)
            | HirPattern::StringLiteral { .. }
            | HirPattern::NullLiteral
            | HirPattern::IntRange { .. }
            | HirPattern::ConstEq { .. }
            | HirPattern::Or(_)
            | HirPattern::Struct { .. }
            | HirPattern::Unsupported(_) => None,
        }
    }
}

/// `unshare s` — the speculative payload recovery.
///
/// The decrement it performs is a real refcount decrement, so it owes the same
/// question every `RefcountDec` owes: does this pointer need its null guard.
/// The answer is not the operand's type alone — a value read out of a
/// container holds a null a non-nullable element type denies, because the slot
/// was zeroed before the program wrote it — so it reads the operand's
/// **shape**, which is a fact sema states and codegen may not re-derive
/// (CONV-001). Stamped where the node is built, read at the emit site.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirTryUnwrap {
    /// The `Shared<T>` handle whose payload is being recovered.
    pub inner: Box<HirExpr>,
    /// Whether the decrement keeps its null guard.
    #[serde(default)]
    pub nullability: axle_hir_core::verdict::PointerNullability,
}
