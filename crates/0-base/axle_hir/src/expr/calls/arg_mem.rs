//! What memory evaluating an expression reads: none, or only what a parameter points at,
//! the refinement of [`HirExpr::is_read_only_expr`] that admits a function to LLVM's
//! `argmem` class.
//!
//! Entry invariant: the HIR is built. Exit invariant: none (pure classifier).

use crate::expr::{HirArithBinary, HirBitBinary, HirExpr, HirExprKind, HirLogicBinary, PlaceStep};

impl HirExpr {
    /// Whether `self` is a [`Self::is_pure_arith_leaf`] tree that compares no text:
    /// comparing two reads the characters behind them
    /// ([`crate::expr::HirCmpBinary::compares_texts`]).
    pub fn is_arith_reading_no_text(&self) -> bool {
        let Some(children) = self.trivial_leaf_children() else {
            return false;
        };
        let compares_texts =
            matches!(&self.kind, HirExprKind::CmpBinary(node) if node.compares_texts());
        !compares_texts && children.iter().all(|c| c.is_arith_reading_no_text())
    }

    /// `true` iff evaluating `self` reads memory **only** through the
    /// function's pointer parameters (or `self`) — every access lands in the
    /// storage a parameter points at — and performs no write, call, allocation,
    /// throw, or other observable effect.
    ///
    /// A strict subset of [`Self::is_read_only_expr`]: it additionally
    /// requires each field / index / deref / tuple projection to read the
    /// storage of a parameter ([`Self::reads_storage_of_a_parameter`]). A read
    /// rooted at a `Local` or `Global` — or any leaf that materialises
    /// non-argument memory (`StringLiteral`) — answers `false`, so the
    /// classifier keeps the function out of the `argmem` class rather than
    /// claim it falsely.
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
            HirExprKind::Field(_)
            | HirExprKind::SafeField(_)
            | HirExprKind::Index(_)
            | HirExprKind::TupleAccess { .. }
            | HirExprKind::Deref(_) => self.reads_storage_of_a_parameter(),
            // The length is read from the header in front of the elements.
            HirExprKind::ArrayLen(l) => l.receiver.is_storage_of_a_parameter(),
            // Pure combinators over argmem-only operands.
            HirExprKind::Unary(u) => u.operand.is_arg_mem_read_expr(),
            HirExprKind::ArithBinary(HirArithBinary { lhs, rhs, .. })
            | HirExprKind::BitBinary(HirBitBinary { lhs, rhs, .. })
            | HirExprKind::LogicBinary(HirLogicBinary { lhs, rhs, .. }) => {
                lhs.is_arg_mem_read_expr() && rhs.is_arg_mem_read_expr()
            }
            // Two texts are compared by reading what each operand points at.
            HirExprKind::CmpBinary(b) => match b.compares_texts() {
                true => b.lhs.is_a_parameter() && b.rhs.is_a_parameter(),
                false => b.lhs.is_arg_mem_read_expr() && b.rhs.is_arg_mem_read_expr(),
            },
            // The same exception `is_read_only_expr` makes: a trapping cast
            // calls out and exits, which no `argmem` claim may cover.
            HirExprKind::Cast(c) => !c.kind.is_trapping() && c.expr.is_arg_mem_read_expr(),
            // `Global` / `StringLiteral` materialise memory outside the parameter
            // set; everything else may write / call / allocate / throw or carries
            // control flow this flat predicate does not track. Listed explicitly so
            // a new variant forces a decision.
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
            | HirExprKind::NewArray(_)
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
            | HirExprKind::Await(_)
            | HirExprKind::HandleIsDone(_)
            | HirExprKind::HandleIsAlive(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_)
            // A function value / capturing closure / env-capture read
            // materialises the closure environment — memory outside the
            // parameter set — so it is never argmem-only.
            | HirExprKind::FnValue(_)
            | HirExprKind::Closure(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Error => false,
        }
    }

    /// Whether `self` is a projection that reads the storage a parameter points at.
    fn reads_storage_of_a_parameter(&self) -> bool {
        match self.place_step() {
            Some(PlaceStep::Field(read) | PlaceStep::SafeField(read)) => {
                read.receiver.is_storage_of_a_parameter()
            }
            Some(PlaceStep::Index(read)) => {
                read.receiver.is_storage_of_a_parameter() && read.idx.is_arg_mem_read_expr()
            }
            Some(PlaceStep::TupleElement(tuple)) => tuple.is_storage_of_a_parameter(),
            Some(PlaceStep::Deref(pointer)) => pointer.is_a_parameter(),
            // `&x` hands out an address, whatever it was taken of.
            Some(PlaceStep::AddrOf(_)) | None => false,
        }
    }

    /// Whether what `self` holds lies in the storage a parameter points at, so that a
    /// projection of it reads that storage.
    ///
    /// ```text
    ///  read         self
    ///  p.v          p            yes
    ///  p.pair.0     p.pair       yes: the tuple is laid out in `p`
    ///  p.child.v    p.child      no: `child` is a pointer `p` holds
    ///  xs[i].v      xs[i]        no: the slot holds a pointer
    ///  (*p).v       *p           no: what `p` points at may be a pointer
    /// ```
    ///
    /// LLVM's `argmem` is the memory reached through a pointer computed from an
    /// argument. A pointer loaded from that memory leads out of it, so a step is
    /// followed only through a value whose type alone says it is laid out in its
    /// holder. A `struct` is not told from a class here, and is refused: the claim
    /// is then the weaker `memory(read)`.
    ///
    /// A `Local` is refused as well: what it points at takes alias tracking this
    /// walk does not do.
    fn is_storage_of_a_parameter(&self) -> bool {
        let is_laid_out_in_its_holder = self.ty.is_inline_aggregate();
        self.is_a_parameter() || (is_laid_out_in_its_holder && self.reads_storage_of_a_parameter())
    }

    fn is_a_parameter(&self) -> bool {
        matches!(self.kind, HirExprKind::Param(_) | HirExprKind::SelfExpr)
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{GlobalId, HirNodeId, LocalId, ParamId, TypeId};
    use axle_hir_core::ops::CmpOp;
    use axle_hir_core::positions::FieldIndex;
    use axle_hir_core::ty::{ArraySize, HirType};
    use axle_hir_core::verdict::{AccessBytes, HirLenSource};

    use super::*;
    use crate::expr::{HirCmpBinary, HirFieldExpr, HirIndexExpr};

    fn expr(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I32, kind)
    }

    fn param(id: u32) -> HirExpr {
        expr(HirExprKind::Param(ParamId::new(id)))
    }

    fn of_type(ty: HirType, place: HirExpr) -> HirExpr {
        HirExpr { ty, ..place }
    }

    fn element_of(tuple: HirExpr) -> HirExpr {
        expr(HirExprKind::TupleAccess {
            base: Box::new(tuple),
            index: FieldIndex::new(0),
        })
    }

    fn object() -> HirType {
        HirType::HeapOwned(Box::new(HirType::User(TypeId::new(1))))
    }

    fn array_of(elem: HirType, size: ArraySize) -> HirType {
        HirType::Array {
            elem: Box::new(elem),
            size,
        }
    }

    fn comparison(lhs: HirExpr, rhs: HirExpr, unified_ty: HirType) -> HirExpr {
        expr(HirExprKind::CmpBinary(HirCmpBinary {
            op: CmpOp::Eq,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
            unified_ty,
            signedness: Default::default(),
        }))
    }

    fn field_of(receiver: HirExpr) -> HirExpr {
        expr(HirExprKind::Field(HirFieldExpr::new(
            Box::new(receiver),
            FieldIndex::new(0),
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
            bytes: AccessBytes::default(),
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

    /// `p.child.v`, `xs[i].v`, `rows[i][j]`, `(*p).v`: each loads a pointer out of the
    /// argument and reads behind it.
    #[test]
    fn test_is_arg_mem_read_behind_a_pointer_the_argument_holds_is_not_argmem() {
        let buffer = || array_of(HirType::I32, ArraySize::Dynamic);
        let child = || of_type(object(), field_of(param(0)));
        let behind_a_pointer = [
            field_of(child()),
            field_of(of_type(object(), index_of(param(0), param(1)))),
            index_of(of_type(buffer(), index_of(param(0), param(1))), param(1)),
            index_of(of_type(buffer(), field_of(param(0))), param(1)),
            field_of(of_type(HirType::String, field_of(param(0)))),
            field_of(of_type(HirType::User(TypeId::new(1)), field_of(param(0)))),
            expr(HirExprKind::Deref(Box::new(child()))),
            field_of(of_type(
                object(),
                expr(HirExprKind::Deref(Box::new(param(0)))),
            )),
            field_of(of_type(
                object(),
                expr(HirExprKind::Deref(Box::new(child()))),
            )),
        ];
        for read in behind_a_pointer {
            assert!(!read.is_arg_mem_read_expr(), "{read:?}");
        }
    }

    /// `p.pair.0`, `p.grid[i]`, `grid[i][j]`: the value is laid out in its holder.
    #[test]
    fn test_is_arg_mem_read_inside_a_value_laid_out_in_the_argument_is_argmem() {
        let pair = || HirType::Tuple(vec![HirType::I32, HirType::I32].into());
        let row = || array_of(HirType::I32, ArraySize::Static(2));
        let laid_out = [
            element_of(of_type(pair(), field_of(param(0)))),
            index_of(of_type(row(), field_of(param(0))), param(1)),
            index_of(of_type(row(), index_of(param(0), param(1))), param(1)),
            element_of(of_type(
                pair(),
                expr(HirExprKind::Deref(Box::new(param(0)))),
            )),
        ];
        for read in laid_out {
            assert!(read.is_arg_mem_read_expr(), "{read:?}");
        }
    }

    /// The comparison is found at the root and under another operator.
    #[test]
    fn test_is_arith_reading_no_text_refuses_a_comparison_of_texts() {
        let comparing = |unified_ty: HirType| comparison(param(0), param(1), unified_ty);
        let beside = |operand: HirExpr| comparison(param(2), operand, HirType::Bool);

        assert!(comparing(HirType::I64).is_arith_reading_no_text());
        assert!(beside(comparing(HirType::I64)).is_arith_reading_no_text());
        assert!(!comparing(HirType::String).is_arith_reading_no_text());
        assert!(!beside(comparing(HirType::String)).is_arith_reading_no_text());
        assert!(!beside(field_of(param(0))).is_arith_reading_no_text());
    }

    /// Two texts are compared by reading the characters each operand points at.
    #[test]
    fn test_is_arg_mem_read_comparing_texts_asks_what_the_operands_point_at() {
        let equal = |lhs: HirExpr, unified_ty: HirType| {
            comparison(lhs, param(1), unified_ty).is_arg_mem_read_expr()
        };
        let name = || of_type(HirType::String, field_of(param(0)));

        assert!(equal(param(0), HirType::String));
        assert!(!equal(name(), HirType::String));
        assert!(equal(field_of(param(0)), HirType::I32));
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
