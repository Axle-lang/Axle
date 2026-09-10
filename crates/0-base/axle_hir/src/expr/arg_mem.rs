//! Argument-memory classification — the pointer-root refinement of
//! [`HirExpr::is_read_only_expr`].
//!
//! A read-only body earns LLVM `memory(read)`; when *every* memory
//! access it performs is reached exclusively through the function's own
//! pointer parameters (`self` included), the sharper
//! `memory(argmem: read)` applies — LLVM may then assume the function
//! touches no global / captured / heap-rooted state. [`axle_sema`]'s
//! `hir_analyses::purity` consumes [`HirExpr::is_arg_mem_read_expr`] to
//! promote such a body from `MemoryEffect::ReadOnly` to
//! `MemoryEffect::ArgMemRead`.
//!
//! Conservative by construction: a memory access whose base is a
//! `Local` (which could alias a global or a captured pointer), a
//! `Global`, or any computed value answers `false` and the body falls
//! back to the coarser `memory(read)` — a false `argmem` claim would
//! let LLVM reorder past a global read it cannot see, a miscompile.
//!
//! [`axle_sema`]: ../../../axle_sema/index.html

use super::{HirExpr, HirExprKind};

impl HirExpr {
    /// `true` iff evaluating `self` reads memory **only** through the
    /// function's pointer parameters (or `self`) — every dereference is
    /// param-rooted — and performs no write, call, allocation, throw, or
    /// other observable effect.
    ///
    /// A strict subset of [`Self::is_read_only_expr`]: it additionally
    /// requires that the base of each field / index / deref / tuple
    /// projection be a `Param` / `SelfExpr` reached through projections
    /// alone. A read rooted at a `Local` or `Global` — or any leaf that
    /// materialises non-argument memory (`StringLiteral`) — answers
    /// `false`, so the classifier keeps the function out of the `argmem`
    /// class rather than claim it falsely.
    ///
    /// A new `HirExprKind` joining the enum trips the
    /// `wildcard_enum_match_arm` deny-lint and defaults to "not provably
    /// argmem-only" until a maintainer classifies it.
    pub fn is_arg_mem_read_expr(&self) -> bool {
        match &self.kind {
            // A prefetch touches a line the function was never handed: the
            // address is a gather target, not an argument's own storage.
            HirExprKind::Prefetch(_) => false,
            // Leaves that touch no memory at all (a bare local / param
            // read is a scalar value, not a dereference).
            HirExprKind::IntLiteral(_)
            | HirExprKind::LayoutQuery(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::NullLiteral
            | HirExprKind::Local(_)
            | HirExprKind::Param(_)
            | HirExprKind::SelfExpr => true,
            // Memory reads — argmem-only iff the dereferenced place is
            // rooted at a parameter and every index sub-expression is
            // itself argmem-only.
            HirExprKind::Field(f) | HirExprKind::SafeField(f) => f.receiver.is_param_rooted_place(),
            HirExprKind::Index(i) => {
                i.receiver.is_param_rooted_place() && i.idx.is_arg_mem_read_expr()
            }
            HirExprKind::Deref(inner) => inner.is_param_rooted_place(),
            HirExprKind::ArrayLen(l) => l.receiver.is_param_rooted_place(),
            HirExprKind::TupleAccess { base, .. } => base.is_param_rooted_place(),
            // Pure combinators over argmem-only operands.
            HirExprKind::Unary(u) => u.operand.is_arg_mem_read_expr(),
            HirExprKind::ArithBinary(b) => {
                b.lhs.is_arg_mem_read_expr() && b.rhs.is_arg_mem_read_expr()
            }
            HirExprKind::CmpBinary(b) => {
                b.lhs.is_arg_mem_read_expr() && b.rhs.is_arg_mem_read_expr()
            }
            HirExprKind::BitBinary(b) => {
                b.lhs.is_arg_mem_read_expr() && b.rhs.is_arg_mem_read_expr()
            }
            HirExprKind::LogicBinary(b) => {
                b.lhs.is_arg_mem_read_expr() && b.rhs.is_arg_mem_read_expr()
            }
            // The same exception `is_read_only_expr` makes: a trapping cast
            // calls out and exits, which no `argmem` claim may cover.
            HirExprKind::Cast(c) => !c.kind.is_trapping() && c.expr.is_arg_mem_read_expr(),
            // `Global` / `StringLiteral` materialise memory outside the
            // parameter set; everything else may write / call / allocate
            // / throw or carries control flow this flat predicate does
            // not track. Listed explicitly so the deny-lint forces a
            // decision when a new variant lands.
            HirExprKind::StringLiteral(_)
            | HirExprKind::Global(_)
            | HirExprKind::ScopedPath { .. }
            | HirExprKind::EnumCtor { .. }
            | HirExprKind::RangeBinary(_)
            | HirExprKind::StringConcat { .. }
            | HirExprKind::Call(_)
            | HirExprKind::StackAlloc(_)
            | HirExprKind::ArenaAlloc(_)
            | HirExprKind::HeapAlloc(_)
            | HirExprKind::SharedAlloc(_)
            | HirExprKind::MallocArray(_)
            | HirExprKind::StructInit(_)
            | HirExprKind::ArrayInit(_)
            | HirExprKind::HeapArrayInit { .. }
            | HirExprKind::ArrayConcat { .. }
            | HirExprKind::ArrayRepeat { .. }
            | HirExprKind::TupleInit(_)
            | HirExprKind::Block(_)
            | HirExprKind::Ternary(_)
            | HirExprKind::Match(_)
            | HirExprKind::MatchType(_)
            | HirExprKind::NullCoalesce(_)
            | HirExprKind::Assign(_)
            | HirExprKind::Compound(_)
            | HirExprKind::IncDec(_)
            | HirExprKind::AddrOf(_)
            | HirExprKind::RefcountInc { .. }
            | HirExprKind::RefcountDec { .. }
            | HirExprKind::ShareOwned(_)
            | HirExprKind::TryUnwrapShared(_)
            | HirExprKind::Downgrade(_)
            | HirExprKind::UpgradeWeak(_)
            | HirExprKind::WeakDec(_)
            | HirExprKind::TypeCheck(_)
            | HirExprKind::Spawn(_)
            | HirExprKind::AsyncBlock(_)
            | HirExprKind::Await(_)
            | HirExprKind::TaskIsAlive(_)
            | HirExprKind::FutureIsDone(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_)
            | HirExprKind::Lambda(_)
            // A function value / capturing closure / env-capture read
            // materialises the closure environment — memory outside the
            // parameter set — so it is never argmem-only.
            | HirExprKind::FnValue(_)
            | HirExprKind::Closure(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Error => false,
        }
    }

    /// `true` iff `self` is a memory place — or the pointer to one —
    /// whose base is a **parameter** (`Param` / `SelfExpr`) reached only
    /// through field / index / deref / tuple projections.
    ///
    /// A `Local` base is deliberately rejected: proving a local aliases
    /// a parameter needs alias tracking this cheap walk does not do, so
    /// the conservative answer keeps the enclosing access out of the
    /// `argmem` class. An index sub-expression must itself be
    /// argmem-only, else the projection reads non-argument memory to
    /// compute the offset.
    fn is_param_rooted_place(&self) -> bool {
        let mut cur = self;
        loop {
            let kind = &cur.kind;
            if matches!(kind, HirExprKind::Param(_) | HirExprKind::SelfExpr) {
                return true;
            } else if let HirExprKind::Field(f) | HirExprKind::SafeField(f) = kind {
                cur = &f.receiver;
            } else if let HirExprKind::Deref(inner) = kind {
                cur = inner;
            } else if let HirExprKind::TupleAccess { base, .. } = kind {
                cur = base;
            } else if let HirExprKind::Index(i) = kind {
                if !i.idx.is_arg_mem_read_expr() {
                    return false;
                }
                cur = &i.receiver;
            } else {
                return false;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::HirLenSource;
    use crate::TypeId;

    use super::*;
    use crate::expr::{HirFieldExpr, HirIndexExpr};
    use crate::ty::HirType;
    use crate::{GlobalId, HirNodeId, LocalId, ParamId};
    use axle_diagnostics::Span;

    fn expr(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I32, kind)
    }

    fn param(id: u32) -> HirExpr {
        expr(HirExprKind::Param(ParamId::new(id)))
    }

    fn field_of(receiver: HirExpr) -> HirExpr {
        expr(HirExprKind::Field(HirFieldExpr::new(
            Box::new(receiver),
            0,
            TypeId::new(1),
        )))
    }

    fn index_of(receiver: HirExpr, idx: HirExpr) -> HirExpr {
        expr(HirExprKind::Index(HirIndexExpr {
            receiver: Box::new(receiver),
            idx: Box::new(idx),
            idx_signedness: Default::default(),
            check: Default::default(),
            len_source: HirLenSource::Unknown,
        }))
    }

    #[test]
    fn test_is_arg_mem_read_param_field_is_argmem() {
        // `p.field` — read rooted at a parameter → argmem-only.
        assert!(field_of(param(0)).is_arg_mem_read_expr());
    }

    #[test]
    fn test_is_arg_mem_read_param_index_param_idx_is_argmem() {
        // `p[q]` — receiver and index both param-rooted → argmem-only.
        assert!(index_of(param(0), param(1)).is_arg_mem_read_expr());
    }

    #[test]
    fn test_is_arg_mem_read_deref_param_is_argmem() {
        // `*p` — deref of a pointer parameter → argmem-only.
        assert!(expr(HirExprKind::Deref(Box::new(param(0)))).is_arg_mem_read_expr());
    }

    #[test]
    fn test_is_arg_mem_read_local_field_is_not_argmem() {
        // `local.field` — a local pointer may alias a global / capture,
        // so the read is not provably argmem-only.
        let local = expr(HirExprKind::Local(LocalId::new(0)));
        assert!(!field_of(local).is_arg_mem_read_expr());
    }

    #[test]
    fn test_is_arg_mem_read_global_is_not_argmem() {
        // A global read is not argument memory.
        assert!(!expr(HirExprKind::Global(GlobalId::new(0))).is_arg_mem_read_expr());
    }

    #[test]
    fn test_is_arg_mem_read_index_with_local_idx_is_not_argmem() {
        // `p[local.field]` — the index reads non-argument memory to
        // compute the offset, so the whole access is not argmem-only.
        let local = expr(HirExprKind::Local(LocalId::new(0)));
        let idx = field_of(local);
        assert!(!index_of(param(0), idx).is_arg_mem_read_expr());
    }

    #[test]
    fn test_is_arg_mem_read_bare_local_is_argmem() {
        // A scalar local read touches no observable memory.
        assert!(expr(HirExprKind::Local(LocalId::new(0))).is_arg_mem_read_expr());
    }
}
