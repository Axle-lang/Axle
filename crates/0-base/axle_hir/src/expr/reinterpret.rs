//! Which accesses may not say what their bytes hold.
//!
//! A `ptr<T>` is the language's reinterpretation tool: the pointee type is how
//! this access *reads* the bytes, not a claim about what is stored there. So
//! an access reached through one promises nothing — neither the alias class
//! (`axle_codegen`'s `!tbaa`, whose tree is flat, so two leaves are always
//! told they are disjoint) nor the natural alignment of an address the program
//! computed as a byte offset.
//!
//! Entry: a place, as a write's [`HirLValue`] or as the receiver expression a
//! read projects from. Exit: whether the access may carry those promises. A
//! store tagged `i32` that a byte load is told cannot see it is the miscompile
//! this rule exists for, and it takes only one of the two halves to be wrong.
//!
//! Which way conservative runs: towards **stating nothing**. A false `true`
//! costs an optimisation on one access; a false `false` is a store the
//! optimiser may drop. That is why the halves are allowed to differ in one
//! place and only in that direction — the write side answers `true` for every
//! `*p = v` without asking what `p` is, which is wider than the read side's
//! answer for the same place. An untagged store is one LLVM assumes may touch
//! anything, so it blocks a forwarding the read's tag would have allowed; the
//! reverse pairing is the one that deletes a write.

use super::{HirExpr, HirExprKind, HirLValue};

impl HirLValue {
    /// Does a write here land in bytes the program may read back under
    /// another type?
    ///
    /// True for a raw-pointer access: `*p = v`, `p[i] = v` and `(*p).f = v`
    /// are the same reinterpretation spelled three ways. A projection asks its
    /// receiver, because it is the root of the addressing chain that decides —
    /// `(*p).f` addresses the bytes `p` names, whatever the field's own
    /// declared type is.
    ///
    /// `*p = v` answers `true` whatever `p` is, where the read side asks the
    /// operand's type. A write through a typed pointer is a store this could
    /// tag and does not, which costs an optimisation and states nothing false;
    /// the module doc has why that asymmetry is the admissible one.
    ///
    /// Enumerated with no `_`, so a new addressing mode is classified here
    /// rather than inheriting the promise.
    pub fn reinterprets_bytes(&self) -> bool {
        match self {
            HirLValue::Deref(_) => true,
            HirLValue::Field { receiver, .. } => receiver.reinterprets_bytes(),
            HirLValue::Index { receiver, .. } => {
                receiver.ty.is_raw_pointer() || receiver.reinterprets_bytes()
            }
            HirLValue::Local(_) | HirLValue::Param(_) => false,
            HirLValue::Error => false,
        }
    }
}

impl HirExpr {
    /// Does a read of this place come out of bytes a raw pointer reached?
    ///
    /// The read-side twin of [`HirLValue::reinterprets_bytes`], asked of the
    /// expression a projection hangs off. Only the addressing chain continues
    /// the question: a call, an operator or a literal produces a *value* with
    /// storage of its own, and a field of it holds the type it was made from.
    ///
    /// Enumerated with no `_`, for the same reason and in the same direction.
    pub fn reinterprets_bytes(&self) -> bool {
        match &self.kind {
            // `*p` — the operand is the pointer, so its type is the verdict.
            HirExprKind::Deref(inner) => inner.ty.is_raw_pointer(),
            // A projection addresses its receiver's bytes.
            HirExprKind::Field(f) | HirExprKind::SafeField(f) => f.receiver.reinterprets_bytes(),
            HirExprKind::Index(i) => {
                i.receiver.ty.is_raw_pointer() || i.receiver.reinterprets_bytes()
            }
            HirExprKind::TupleAccess { base, .. } => base.reinterprets_bytes(),
            // A named root holds the type it was declared at, and everything
            // else is a value this expression produced.
            HirExprKind::Local(_)
            | HirExprKind::Param(_)
            | HirExprKind::Global(_)
            | HirExprKind::SelfExpr
            | HirExprKind::IntLiteral(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::StringLiteral(_)
            | HirExprKind::NullLiteral
            | HirExprKind::ArrayLen(_)
            | HirExprKind::ScopedPath { .. }
            | HirExprKind::EnumCtor { .. }
            | HirExprKind::ArithBinary(_)
            | HirExprKind::CmpBinary(_)
            | HirExprKind::LogicBinary(_)
            | HirExprKind::BitBinary(_)
            | HirExprKind::RangeBinary(_)
            | HirExprKind::StringConcat { .. }
            | HirExprKind::Unary(_)
            | HirExprKind::Call(_)
            | HirExprKind::StackAlloc(_)
            | HirExprKind::ArenaAlloc(_)
            | HirExprKind::HeapAlloc(_)
            | HirExprKind::SharedAlloc(_)
            | HirExprKind::MallocArray(_)
            | HirExprKind::StructInit(_)
            | HirExprKind::ArrayInit(_)
            | HirExprKind::HeapArrayInit { .. }
            | HirExprKind::ArrayRepeat { .. }
            | HirExprKind::ArrayConcat { .. }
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
            | HirExprKind::LayoutQuery(_)
            | HirExprKind::Cast(_)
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
            | HirExprKind::FnValue(_)
            | HirExprKind::Closure(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Prefetch(_)
            | HirExprKind::Error => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;

    use super::*;
    use crate::expr::signedness::{BoundsCheckPolicy, HirLenSource, IndexSignedness};
    use crate::expr::{HirFieldExpr, HirIndexExpr};
    use crate::ids::{HirNodeId, LocalId, TypeId};
    use crate::ty::{ArraySize, HirType};

    fn expr(ty: HirType, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(1), Span::dummy(), ty, kind)
    }

    fn local(ty: HirType) -> HirExpr {
        expr(ty, HirExprKind::Local(LocalId::new(0)))
    }

    fn raw_pointer_to_a_class() -> HirExpr {
        local(HirType::Ptr(Some(Box::new(HirType::User(TypeId::new(3))))))
    }

    /// `*p` — the pointer's own type is the verdict, so a deref of anything
    /// else keeps its promises. Both directions, because a rule written as
    /// "a deref states nothing" would pass the first assertion alone and cost
    /// every `T&` read its alias tag.
    #[test]
    fn test_reinterprets_bytes_answers_for_the_dereferenced_pointer() {
        let raw = expr(
            HirType::User(TypeId::new(3)),
            HirExprKind::Deref(Box::new(raw_pointer_to_a_class())),
        );
        assert!(raw.reinterprets_bytes());

        let borrowed = expr(
            HirType::User(TypeId::new(3)),
            HirExprKind::Deref(Box::new(local(HirType::Borrow(Box::new(HirType::User(
                TypeId::new(3),
            )))))),
        );
        assert!(!borrowed.reinterprets_bytes());
    }

    /// `(*p).f` — the field's own declared type says nothing about the bytes
    /// under it, so the chain is walked to its root. This is the FFI idiom
    /// (`extern "C" fn f(v : ptr<Vec3>)` reaches `(*v).x`), and reading only
    /// the leaf tagged the store `i32` while a byte read beside it was told
    /// the two could not meet.
    #[test]
    fn test_reinterprets_bytes_follows_a_field_projection_to_its_root() {
        let field = |receiver: HirExpr| {
            expr(
                HirType::I32,
                HirExprKind::Field(HirFieldExpr::new(Box::new(receiver), 0, TypeId::new(3))),
            )
        };
        let through_a_pointer = field(expr(
            HirType::User(TypeId::new(3)),
            HirExprKind::Deref(Box::new(raw_pointer_to_a_class())),
        ));
        assert!(through_a_pointer.reinterprets_bytes());

        assert!(!field(local(HirType::User(TypeId::new(3)))).reinterprets_bytes());
    }

    /// A value the expression produced has storage of its own, whatever it was
    /// computed from: a field of a call's result holds the type it was made
    /// from even where an argument was a raw pointer.
    #[test]
    fn test_reinterprets_bytes_stops_at_a_value_the_expression_produced() {
        let produced = expr(HirType::User(TypeId::new(3)), HirExprKind::SelfExpr);
        assert!(!produced.reinterprets_bytes());
        assert!(!local(HirType::I32).reinterprets_bytes());
    }

    /// The write side answers alike for the three spellings — that agreement
    /// is the rule: a store and the load that reads it back must not disagree
    /// about whether the bytes have a type.
    #[test]
    fn test_lvalue_reinterprets_bytes_matches_the_read_side_on_every_spelling() {
        assert!(HirLValue::Deref(Box::new(raw_pointer_to_a_class())).reinterprets_bytes());
        assert!(HirLValue::Field {
            receiver: Box::new(expr(
                HirType::User(TypeId::new(3)),
                HirExprKind::Deref(Box::new(raw_pointer_to_a_class())),
            )),
            index: 0,
            origin: TypeId::new(3),
        }
        .reinterprets_bytes());
        assert!(!HirLValue::Local(LocalId::new(0)).reinterprets_bytes());
    }

    /// `p[i]` is `*(p + i)` written the other way round, and an element of
    /// something *itself* reached through a pointer is the same question one
    /// level down.
    #[test]
    fn test_reinterprets_bytes_answers_for_an_indexed_receiver_and_its_chain() {
        let index = |receiver: HirExpr| {
            expr(
                HirType::I32,
                HirExprKind::Index(HirIndexExpr {
                    receiver: Box::new(receiver),
                    idx: Box::new(local(HirType::I64)),
                    idx_signedness: IndexSignedness::default(),
                    check: BoundsCheckPolicy::default(),
                    len_source: HirLenSource::default(),
                }),
            )
        };
        assert!(index(local(HirType::Ptr(Some(Box::new(HirType::I32))))).reinterprets_bytes());
        assert!(!index(local(HirType::Array {
            elem: Box::new(HirType::I32),
            size: ArraySize::Dynamic,
        }))
        .reinterprets_bytes());
    }
}
