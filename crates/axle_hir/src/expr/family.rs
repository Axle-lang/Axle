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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ExprFamily {
    /// `IntLiteral` / `FloatLiteral` / `BoolLiteral` / `CharLiteral` /
    /// `StringLiteral` / `NullLiteral`.
    Literal,
    /// A read of an addressable location: `Local`, `Param`, `Global`,
    /// `Field`, `SafeField`, `Index`, `ScopedPath`, `This`, `TupleAccess`.
    Place,
    /// `ArithBinary`, `CmpBinary`, `LogicBinary`, `BitBinary`,
    /// `RangeBinary`, `StringConcat`, `Unary`.
    Operator,
    /// A resolved `Call`.
    Call,
    /// Storage-producing allocation: `StackAlloc`, `ArenaAlloc`, `HeapAlloc`,
    /// `SharedAlloc`, `MallocArray`, `ArrayRepeat`.
    Alloc,
    /// Composite literal: `StructInit`, `ArrayInit`, `TupleInit`, `EnumCtor`.
    Aggregate,
    /// Control flow in value position: `Block`, `If`, `Ternary`, `Match`,
    /// `NullCoalesce`.
    ControlFlow,
    /// A store: `Assign`, `Compound`, `IncDec`.
    Mutation,
    /// `Deref`, `AddrOf`.
    MemoryOp,
    /// Compiler-inserted refcount transitions: `RefcountInc`, `RefcountDec`,
    /// `ShareOwned`, `TryUnwrapShared`, `Downgrade`, `UpgradeWeak`, `WeakDec`.
    RcOp,
    /// `Cast`, `TypeCheck`.
    Cast,
    /// `Spawn`, `AsyncBlock`, `Await`, `TaskIsAlive`, `FutureIsDone`,
    /// `AwaitTimeout`, `CoroCreate`.
    Concurrency,
    /// `Lambda`.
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
            | HirExprKind::This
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
            | HirExprKind::ArrayRepeat { .. } => ExprFamily::Alloc,

            HirExprKind::StructInit(_)
            | HirExprKind::ArrayInit(_)
            | HirExprKind::TupleInit(_)
            | HirExprKind::EnumCtor { .. } => ExprFamily::Aggregate,

            HirExprKind::Block(_)
            | HirExprKind::If(_)
            | HirExprKind::Ternary(_)
            | HirExprKind::Match(_)
            | HirExprKind::NullCoalesce(_) => ExprFamily::ControlFlow,

            HirExprKind::Assign(_) | HirExprKind::Compound(_) | HirExprKind::IncDec(_) => {
                ExprFamily::Mutation
            }

            HirExprKind::Deref(_) | HirExprKind::AddrOf(_) => ExprFamily::MemoryOp,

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
            | HirExprKind::CoroCreate(_) => ExprFamily::Concurrency,

            HirExprKind::Lambda(_) => ExprFamily::Lambda,

            HirExprKind::Error => ExprFamily::Error,
        }
    }
}
