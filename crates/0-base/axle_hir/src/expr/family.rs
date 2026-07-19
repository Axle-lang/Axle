//! `ExprFamily` — the semantic family of a (flat) [`HirExprKind`] variant.
//!
//! `HirExprKind` stays flat (no nesting at construction sites). This is the
//! **single** place that maps each variant to its family, so a pass that
//! reasons by family routes through [`HirExprKind::family`] instead of
//! re-enumerating variants, and the family projections ([`super::project`])
//! are built against the same taxonomy.
//!
//! Entry/exit invariant: [`HirExprKind::family`] has no wildcard arm. The
//! `wildcard_enum_match_arm = "deny"` lint active in this crate forces every
//! new `HirExprKind` variant to be classified here before the crate compiles
//! — the taxonomy can never silently drift.

use super::HirExprKind;

/// The semantic family a [`HirExprKind`] variant belongs to. Small, closed,
/// and stable: a `_` arm over `ExprFamily` is legitimate, because adding a
/// family is a deliberate taxonomy change, not a routine leaf addition.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum ExprFamily {
    /// `IntLiteral` / `FloatLiteral` / `BoolLiteral` / `CharLiteral` /
    /// `StringLiteral` / `NullLiteral`.
    Literal,
    /// A read of an addressable location: `Local`, `Param`, `Global`,
    /// `Field`, `SafeField`, `Index`, `ScopedPath`, `SelfExpr`,
    /// `EnvCapture`, `TupleAccess`.
    Place,
    /// `ArithBinary`, `CmpBinary`, `LogicBinary`, `BitBinary`,
    /// `RangeBinary`, `StringConcat`, `Unary`.
    Operator,
    /// A resolved `Call`.
    Call,
    /// Storage-producing allocation: `StackAlloc`, `ArenaAlloc`, `HeapAlloc`,
    /// `SharedAlloc`, `MallocArray`, `ArrayRepeat`, `HeapArrayInit`,
    /// `ArrayConcat`.
    Alloc,
    /// Composite literal: `StructInit`, `ArrayInit`, `TupleInit`, `EnumCtor`.
    Aggregate,
    /// Control flow in value position: `Block`, `Ternary` (the lowered form
    /// of a value-position `if`), `Match`, `MatchType`, `NullCoalesce`.
    ControlFlow,
    /// A store: `Assign`, `Compound`, `IncDec`.
    Mutation,
    /// `Deref`, `AddrOf`, `ArrayLen`.
    MemoryOp,
    /// Compiler-inserted refcount transitions: `RefcountInc`, `RefcountDec`,
    /// `ShareOwned`, `TryUnwrapShared`, `Downgrade`, `UpgradeWeak`, `WeakDec`.
    RcOp,
    /// `Cast`, `TypeCheck`.
    Cast,
    /// `Spawn`, `AsyncBlock`, `Await`, `TaskIsAlive`, `FutureIsDone`,
    /// `AwaitTimeout`, `CoroCreate`, `JoinCreate`.
    Concurrency,
    /// `Lambda`, `FnValue`, `Closure` — function-value expressions.
    Lambda,
    /// `Error` — sema already diagnosed.
    Error,
}

impl HirExprKind {
    /// The [`ExprFamily`] this variant belongs to. The single exhaustive
    /// variant→family map in the codebase (no wildcard): a new variant trips
    /// the `wildcard_enum_match_arm` deny-lint here and must be classified
    /// before the crate builds.
    pub fn family(&self) -> ExprFamily {
        match self {
            HirExprKind::IntLiteral(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::StringLiteral(_)
            | HirExprKind::NullLiteral => ExprFamily::Literal,

            HirExprKind::Local(_)
            | HirExprKind::Param(_)
            | HirExprKind::Global(_)
            | HirExprKind::Field(_)
            | HirExprKind::SafeField(_)
            | HirExprKind::Index(_)
            | HirExprKind::ScopedPath { .. }
            | HirExprKind::SelfExpr
            | HirExprKind::EnvCapture(_)
            | HirExprKind::TupleAccess { .. } => ExprFamily::Place,

            HirExprKind::ArithBinary(_)
            | HirExprKind::CmpBinary(_)
            | HirExprKind::LogicBinary(_)
            | HirExprKind::BitBinary(_)
            | HirExprKind::RangeBinary(_)
            | HirExprKind::StringConcat { .. }
            | HirExprKind::Unary(_) => ExprFamily::Operator,

            HirExprKind::Call(_) => ExprFamily::Call,

            HirExprKind::StackAlloc(_)
            | HirExprKind::ArenaAlloc(_)
            | HirExprKind::HeapAlloc(_)
            | HirExprKind::SharedAlloc(_)
            | HirExprKind::MallocArray(_)
            | HirExprKind::ArrayRepeat { .. }
            | HirExprKind::HeapArrayInit { .. }
            | HirExprKind::ArrayConcat { .. } => ExprFamily::Alloc,

            HirExprKind::StructInit(_)
            | HirExprKind::ArrayInit(_)
            | HirExprKind::TupleInit(_)
            | HirExprKind::EnumCtor { .. } => ExprFamily::Aggregate,

            HirExprKind::Block(_)
            | HirExprKind::Ternary(_)
            | HirExprKind::Match(_)
            | HirExprKind::MatchType(_)
            | HirExprKind::NullCoalesce(_) => ExprFamily::ControlFlow,

            HirExprKind::Assign(_) | HirExprKind::Compound(_) | HirExprKind::IncDec(_) => {
                ExprFamily::Mutation
            }

            HirExprKind::Deref(_) | HirExprKind::AddrOf(_) | HirExprKind::ArrayLen(_) => {
                ExprFamily::MemoryOp
            }

            HirExprKind::RefcountInc { .. }
            | HirExprKind::RefcountDec { .. }
            | HirExprKind::ShareOwned(_)
            | HirExprKind::TryUnwrapShared(_)
            | HirExprKind::Downgrade(_)
            | HirExprKind::UpgradeWeak(_)
            | HirExprKind::WeakDec(_) => ExprFamily::RcOp,

            HirExprKind::Cast(_) | HirExprKind::TypeCheck(_) => ExprFamily::Cast,

            HirExprKind::Spawn(_)
            | HirExprKind::AsyncBlock(_)
            | HirExprKind::Await(_)
            | HirExprKind::TaskIsAlive(_)
            | HirExprKind::FutureIsDone(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_) => ExprFamily::Concurrency,

            HirExprKind::Lambda(_) | HirExprKind::FnValue(_) | HirExprKind::Closure(_) => {
                ExprFamily::Lambda
            }

            HirExprKind::Error => ExprFamily::Error,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::expr::{HirExpr, HirExprKind};
    use crate::ids::{HirNodeId, LocalId, ParamId, StringId};
    use crate::ty::HirType;
    use axle_diagnostics::Span;

    fn filler() -> Box<HirExpr> {
        Box::new(HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(0),
        ))
    }

    #[test]
    fn literal_variants_map_to_literal_family() {
        for k in [
            HirExprKind::IntLiteral(0),
            HirExprKind::FloatLiteral(0.0),
            HirExprKind::BoolLiteral(true),
            HirExprKind::CharLiteral('a'),
            HirExprKind::StringLiteral(StringId::new(0)),
            HirExprKind::NullLiteral,
        ] {
            assert_eq!(k.family(), ExprFamily::Literal, "{k:?}");
        }
    }

    #[test]
    fn place_variants_map_to_place_family() {
        for k in [
            HirExprKind::Local(LocalId::new(0)),
            HirExprKind::Param(ParamId::new(0)),
            HirExprKind::SelfExpr,
        ] {
            assert_eq!(k.family(), ExprFamily::Place, "{k:?}");
        }
    }

    #[test]
    fn aggregate_memory_and_error_families() {
        assert_eq!(
            HirExprKind::TupleInit(vec![]).family(),
            ExprFamily::Aggregate
        );
        assert_eq!(
            HirExprKind::ArrayInit(vec![]).family(),
            ExprFamily::Aggregate
        );
        assert_eq!(HirExprKind::Deref(filler()).family(), ExprFamily::MemoryOp);
        assert_eq!(HirExprKind::AddrOf(filler()).family(), ExprFamily::MemoryOp);
        assert_eq!(HirExprKind::Error.family(), ExprFamily::Error);
    }
}
