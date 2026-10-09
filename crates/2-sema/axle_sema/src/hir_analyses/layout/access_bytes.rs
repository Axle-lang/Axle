//! Stamp what each field and index access may claim about the bytes it
//! touches ([`AccessBytes`]), read and write.
//!
//! An access reached through a `ptr<T>` reads bytes the program may have
//! written under another type, so it may state nothing about them — no alias
//! tag, no value range, no natural alignment. The verdict is a property of the
//! whole addressing chain, not of the leaf: `(*p).f` addresses the bytes `p`
//! names whatever `f`'s declared type is, and `(*p).xs[i]` one level further
//! down. Codegen reads the stamp and never walks the chain.
//!
//! Entry: final bodies — every transform that builds a field or index access
//! has run. Exit: every `Field`, `SafeField` and `Index` expression, every
//! `Field` / `Index` lvalue and every vector builtin that addresses a buffer
//! (`CallEffect::buffer_bytes`) carries its verdict. The walk is post-order, so a
//! receiver's own stamp is already the answer for the chain beneath it.
//!
//! Which way conservative runs: a node this pass never reached keeps the
//! `Reinterpreted` default, which costs an optimisation and states nothing
//! false. `*p = v` is not stamped here: [`HirLValue::access_bytes`] answers it
//! for every `p`, for the reason that method gives.

use axle_hir::visitor::{walk_hir_expr_mut, walk_hir_lvalue_mut, HirVisitMut};
use axle_hir::{
    AccessBytes, HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirLValue, HirProgram,
};

/// Stamp every field and index access in the program.
pub(crate) fn run(program: &mut HirProgram) {
    AccessBytesStamper.visit_program(program);
}

struct AccessBytesStamper;

impl HirVisitMut for AccessBytesStamper {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        walk_hir_expr_mut(self, expr);
        if let HirExprKind::Field(f) | HirExprKind::SafeField(f) = &mut expr.kind {
            f.bytes = projected_from(&f.receiver);
        } else if let HirExprKind::Index(i) = &mut expr.kind {
            i.bytes = projected_from(&i.receiver);
        } else if let HirExprKind::Call(call) = &mut expr.kind {
            stamp_lane_buffer(call);
        }
    }

    fn visit_lvalue(&mut self, lvalue: &mut HirLValue) {
        walk_hir_lvalue_mut(self, lvalue);
        match lvalue {
            HirLValue::Field {
                receiver, bytes, ..
            }
            | HirLValue::Index {
                receiver, bytes, ..
            } => *bytes = projected_from(receiver),
            HirLValue::Local(_) | HirLValue::Param(_) | HirLValue::Deref(_) | HirLValue::Error => {}
        }
    }
}

/// A vector `load` / `store` over `buf` reads or writes `buf[i .. i + L)`,
/// the bytes an index into `buf` would, so it takes the verdict that index
/// would carry.
///
/// `storeCompressed` addresses its buffer too and is stamped by the same
/// `addresses_buffer` test, but nothing reads it there: it lowers to a masked
/// compress-store intrinsic, a call that carries no access tag. Stamping it
/// anyway keeps one predicate for "addresses a buffer" rather than a second one
/// for "addresses a buffer through a plain access".
fn stamp_lane_buffer(call: &mut HirCallExpr) {
    let HirCallTarget::VectorBuiltin { op, .. } = &call.target else {
        return;
    };
    if !op.addresses_buffer() {
        return;
    }
    if let Some(buffer) = call.args.first() {
        call.effect.buffer_bytes = projected_from(buffer);
    }
}

/// The verdict for an access that projects out of `receiver`: `p[i]` is
/// `*(p + i)` written the other way round, so a raw-pointer receiver states
/// nothing, and neither does a receiver whose own bytes were reached through
/// one.
fn projected_from(receiver: &HirExpr) -> AccessBytes {
    if receiver.ty.is_raw_pointer() || reaches_raw_bytes(receiver) {
        AccessBytes::Reinterpreted
    } else {
        AccessBytes::Declared
    }
}

/// Does `place` name bytes a raw pointer reached?
///
/// Only the addressing chain continues the question, and a projection in it
/// answers through the stamp the post-order walk already gave it. A named root
/// holds the type it was declared at, and every other expression is a value
/// with storage of its own — a field of a call's result holds the type it was
/// made from even where an argument was a raw pointer.
///
/// Enumerated with no `_`, so a new expression kind is classified here rather
/// than inheriting a promise.
fn reaches_raw_bytes(place: &HirExpr) -> bool {
    match &place.kind {
        // `*p` — the operand is the pointer, so its type is the verdict: a
        // dereferenced borrow keeps its promises.
        HirExprKind::Deref(inner) => inner.ty.is_raw_pointer(),
        HirExprKind::Field(f) | HirExprKind::SafeField(f) => f.bytes == AccessBytes::Reinterpreted,
        HirExprKind::Index(i) => i.bytes == AccessBytes::Reinterpreted,
        HirExprKind::TupleAccess { base, .. } => reaches_raw_bytes(base),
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
        | HirExprKind::HandleIsDone(_)
        | HirExprKind::HandleIsAlive(_)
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

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{
        ArraySize, BoundsCheckPolicy, CallEffect, HirFieldExpr, HirIndexExpr, HirLenSource,
        HirNodeId, HirType, IndexSignedness, LocalId, TypeId, VectorElem, VectorOp, VectorShape,
    };

    use super::*;

    fn expr(ty: HirType, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(1), Span::dummy(), ty, kind)
    }

    fn local(ty: HirType) -> HirExpr {
        expr(ty, HirExprKind::Local(LocalId::new(0)))
    }

    fn class() -> HirType {
        HirType::User(TypeId::new(3))
    }

    fn raw_pointer_to_a_class() -> HirExpr {
        local(HirType::Ptr(Some(Box::new(class()))))
    }

    fn field(receiver: HirExpr) -> HirExpr {
        expr(
            HirType::I32,
            HirExprKind::Field(HirFieldExpr::new(Box::new(receiver), 0, TypeId::new(3))),
        )
    }

    fn index(receiver: HirExpr) -> HirExpr {
        expr(
            HirType::I32,
            HirExprKind::Index(HirIndexExpr {
                receiver: Box::new(receiver),
                idx: Box::new(local(HirType::I64)),
                idx_signedness: IndexSignedness::default(),
                check: BoundsCheckPolicy::default(),
                len_source: HirLenSource::default(),
                bytes: AccessBytes::default(),
            }),
        )
    }

    fn i32_array() -> HirType {
        HirType::Array {
            elem: Box::new(HirType::I32),
            size: ArraySize::Dynamic,
        }
    }

    /// `i32x8.<op>(buffer, i)` — only the buffer matters to the stamp.
    fn lane_call(op: VectorOp, buffer: HirExpr) -> HirExpr {
        expr(
            HirType::Unit,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::VectorBuiltin {
                    shape: VectorShape::new(VectorElem::I32, 8),
                    op,
                },
                args: vec![buffer, local(HirType::I64)],
                callee_span: Span::dummy(),
                effect: CallEffect::default(),
            }),
        )
    }

    /// The buffer verdict a call carries once the pass has run over it.
    fn stamped_buffer(mut e: HirExpr) -> AccessBytes {
        AccessBytesStamper.visit_expr(&mut e);
        match e.kind {
            HirExprKind::Call(call) => call.effect.buffer_bytes,
            other => panic!("not a call: {other:?}"),
        }
    }

    fn deref(pointer: HirExpr) -> HirExpr {
        expr(class(), HirExprKind::Deref(Box::new(pointer)))
    }

    /// The stamp `e` carries once the pass has run over it.
    fn stamped(mut e: HirExpr) -> AccessBytes {
        AccessBytesStamper.visit_expr(&mut e);
        match e.kind {
            HirExprKind::Field(f) => f.bytes,
            HirExprKind::Index(i) => i.bytes,
            other => panic!("not an access: {other:?}"),
        }
    }

    /// `(*p).f` — the field's own declared type says nothing about the bytes
    /// under it, so the chain decides. This is the FFI idiom
    /// (`extern "C" fn f(v : ptr<Vec3>)` reaches `(*v).x`), and reading only
    /// the leaf tagged the store `i32` while a byte read beside it was told
    /// the two could not meet. A deref of a borrow keeps its promises: a rule
    /// written as "a deref states nothing" would pass the first assertion
    /// alone and cost every `T&` read its alias tag.
    #[test]
    fn test_access_bytes_field_through_a_raw_pointer_is_reinterpreted() {
        assert_eq!(
            stamped(field(deref(raw_pointer_to_a_class()))),
            AccessBytes::Reinterpreted
        );
        let borrowed = local(HirType::Borrow(Box::new(class())));
        assert_eq!(stamped(field(deref(borrowed))), AccessBytes::Declared);
        assert_eq!(stamped(field(local(class()))), AccessBytes::Declared);
    }

    /// `p[i]` is `*(p + i)`, and an element of something *itself* reached
    /// through a pointer is the same question one level down — the outer
    /// access reads the inner one's stamp.
    #[test]
    fn test_access_bytes_index_follows_the_chain_to_its_root() {
        let raw = local(HirType::Ptr(Some(Box::new(HirType::I32))));
        assert_eq!(stamped(index(raw)), AccessBytes::Reinterpreted);

        let through_a_pointer = field(deref(raw_pointer_to_a_class()));
        assert_eq!(
            stamped(index(through_a_pointer)),
            AccessBytes::Reinterpreted
        );

        assert_eq!(stamped(index(local(i32_array()))), AccessBytes::Declared);
    }

    /// A lane load or store touches the bytes an index into its buffer
    /// would, so it takes that index's verdict; an op that addresses no
    /// buffer is left at the default, which states nothing.
    #[test]
    fn test_access_bytes_lane_access_takes_its_buffer_verdict() {
        let array = local(i32_array());
        assert_eq!(
            stamped_buffer(lane_call(VectorOp::Load, array.clone())),
            AccessBytes::Declared
        );
        assert_eq!(
            stamped_buffer(lane_call(VectorOp::Store, array.clone())),
            AccessBytes::Declared
        );

        let through_a_pointer = expr(
            i32_array(),
            HirExprKind::Field(HirFieldExpr::new(
                Box::new(deref(raw_pointer_to_a_class())),
                0,
                TypeId::new(3),
            )),
        );
        assert_eq!(
            stamped_buffer(lane_call(VectorOp::Load, through_a_pointer)),
            AccessBytes::Reinterpreted
        );

        assert_eq!(
            stamped_buffer(lane_call(VectorOp::Splat, array)),
            AccessBytes::Reinterpreted
        );
    }

    /// A value the expression produced has storage of its own, whatever it
    /// was computed from.
    #[test]
    fn test_access_bytes_field_of_a_produced_value_is_declared() {
        let produced = expr(class(), HirExprKind::SelfExpr);
        assert_eq!(stamped(field(produced)), AccessBytes::Declared);
    }

    /// The write side reads the same chain, so a store and the load that
    /// reads it back never disagree about whether the bytes have a type;
    /// `*p = v` states nothing whatever `p` is.
    #[test]
    fn test_access_bytes_lvalue_matches_the_read_side() {
        let mut through_a_pointer = HirLValue::Field {
            receiver: Box::new(deref(raw_pointer_to_a_class())),
            index: 0,
            origin: TypeId::new(3),
            bytes: AccessBytes::Declared,
        };
        AccessBytesStamper.visit_lvalue(&mut through_a_pointer);
        assert_eq!(through_a_pointer.access_bytes(), AccessBytes::Reinterpreted);

        let mut named = HirLValue::Field {
            receiver: Box::new(local(class())),
            index: 0,
            origin: TypeId::new(3),
            bytes: AccessBytes::Reinterpreted,
        };
        AccessBytesStamper.visit_lvalue(&mut named);
        assert_eq!(named.access_bytes(), AccessBytes::Declared);

        let borrowed = local(HirType::Borrow(Box::new(class())));
        assert_eq!(
            HirLValue::Deref(Box::new(borrowed)).access_bytes(),
            AccessBytes::Reinterpreted
        );
        assert_eq!(
            HirLValue::Local(LocalId::new(0)).access_bytes(),
            AccessBytes::Declared
        );
    }
}
