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
//! The one thing a raw access may state is an alignment sema **proved** for its
//! address ([`AccessBytes::ReinterpretedAligned`]);
//! `hir_analyses::layout::access_align` owns that proof, and this pass carries
//! its verdict onto each index access.
//!
//! A field's byte offset is the target's record layout, which sema does not own
//! (`hir_analyses::layout::field_layout`), so a field access through a raw
//! pointer states no alignment — the conservative direction.
//!
//! Entry: final bodies — every transform that builds a field or index access
//! has run. Exit: every `Field`, `SafeField` and `Index` expression, every
//! `Field` / `Index` lvalue and every vector builtin that addresses a buffer
//! (`CallEffect::buffer_bytes`) carries its verdict.
//!
//! The walk is post-order, so a receiver's own stamp is already the answer for
//! the chain beneath it.
//!
//! Which way conservative runs: a node this pass never reached keeps the
//! `Reinterpreted` default, which costs an optimisation and states nothing
//! false, and a local a write touches is never given an alignment at all — its
//! initialiser's proof held for a value the store has replaced. An overstated
//! proven alignment is not that shape: it is a misaligned access the optimiser
//! is entitled to assume away.

use axle_hir_core::verdict::AccessBytes;

use axle_hir::expr::{HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirLValue};
use axle_hir::program::HirProgram;
use axle_hir::stmt::HirBlock;
use axle_hir::visitor::{walk_hir_expr_mut, walk_hir_lvalue_mut, HirVisitMut};

use super::access_align::AlignedBases;

/// Stamp every field and index access in the program.
pub(crate) fn run(program: &mut HirProgram) {
    for function in program.functions.iter_mut() {
        stamp_body(&mut function.body);
    }
    for lambda in program.lambdas.iter_mut() {
        stamp_body(&mut lambda.body);
    }
}

/// Stamp one body, from the alignment its declarations prove.
fn stamp_body(body: &mut HirBlock) {
    let aligns = AlignedBases::of(body);
    AccessBytesStamper { aligns }.visit_block(body);
}

#[derive(Debug, Default)]
struct AccessBytesStamper {
    aligns: AlignedBases,
}

impl HirVisitMut for AccessBytesStamper {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        walk_hir_expr_mut(self, expr);
        match &mut expr.kind {
            HirExprKind::Field(f) | HirExprKind::SafeField(f) => {
                let verdict = projected_from(&f.receiver);
                f.set_bytes(verdict);
            }
            HirExprKind::Index(i) => {
                let verdict = index_verdict(&i.receiver, &self.aligns);
                i.set_bytes(verdict);
            }
            HirExprKind::Call(call) => stamp_lane_buffer(call),
            _ => {}
        }
    }

    fn visit_lvalue(&mut self, lvalue: &mut HirLValue) {
        walk_hir_lvalue_mut(self, lvalue);
        match lvalue {
            HirLValue::Field { receiver, .. } => {
                let verdict = projected_from(receiver);
                lvalue.set_field_bytes(verdict);
            }
            HirLValue::Index { receiver, .. } => {
                let verdict = index_verdict(receiver, &self.aligns);
                lvalue.set_index_bytes(verdict);
            }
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
        call.effect.set_buffer_bytes(projected_from(buffer));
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

/// The verdict for `receiver[idx]` — [`projected_from`] refined with the
/// alignment sema proved for the address, when it proved one.
fn index_verdict(receiver: &HirExpr, aligns: &AlignedBases) -> AccessBytes {
    let bytes = projected_from(receiver);
    if bytes != AccessBytes::Reinterpreted {
        return bytes;
    }
    aligns.index_alignment(receiver).map_or(
        AccessBytes::Reinterpreted,
        AccessBytes::ReinterpretedAligned,
    )
}

/// Whether a stamped verdict says its bytes were reached through a raw
/// pointer: a proven alignment refines that verdict and does not lift it.
fn states_nothing_about_bytes(bytes: AccessBytes) -> bool {
    match bytes {
        AccessBytes::Declared => false,
        AccessBytes::Reinterpreted | AccessBytes::ReinterpretedAligned(_) => true,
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
        HirExprKind::Field(f) | HirExprKind::SafeField(f) => states_nothing_about_bytes(f.bytes),
        HirExprKind::Index(i) => states_nothing_about_bytes(i.bytes),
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
        | HirExprKind::NewArray(_)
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
    use axle_common::DataInit;
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId, TypeId};
    use axle_hir_core::ops::CastKind;
    use axle_hir_core::stamp::Stamped;
    use axle_hir_core::ty::{ArraySize, HirType, ProvenAlign, ScalarSignedness};
    use axle_hir_core::vector::{VectorElem, VectorOp, VectorShape};
    use axle_hir_core::verdict::{BoundsCheckPolicy, HirLenSource, IndexSignedness};

    use axle_hir::expr::{
        CallEffect, HirAssignExpr, HirCallExpr, HirCallTarget, HirCastExpr, HirFieldExpr,
        HirIndexExpr,
    };
    use axle_hir::stmt::{HirStmt, HirStmtKind, HirVariableDecl};
    use axle_hir::visitor::HirVisit;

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
                check: Stamped::conservative(BoundsCheckPolicy::Checked),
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
        AccessBytesStamper::default().visit_expr(&mut e);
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
        AccessBytesStamper::default().visit_expr(&mut e);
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
        AccessBytesStamper::default().visit_lvalue(&mut through_a_pointer);
        assert_eq!(through_a_pointer.access_bytes(), AccessBytes::Reinterpreted);

        let mut named = HirLValue::Field {
            receiver: Box::new(local(class())),
            index: 0,
            origin: TypeId::new(3),
            bytes: AccessBytes::Reinterpreted,
        };
        AccessBytesStamper::default().visit_lvalue(&mut named);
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

    // ── The proven-alignment consumer ────────────────────────────────

    fn leaf(ty: HirType) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            ty,
            HirExprKind::IntLiteral(0),
        )
    }

    fn local_read(id: u32, ty: HirType) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            ty,
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    fn ptr_to_i64() -> HirType {
        HirType::Ptr(Some(Box::new(HirType::I64)))
    }

    /// `receiver[k]`, typed as the element.
    fn index_of(receiver: HirExpr, elem: HirType) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            elem,
            HirExprKind::Index(HirIndexExpr {
                receiver: Box::new(receiver),
                idx: Box::new(local_read(9, HirType::I64)),
                idx_signedness: IndexSignedness::default(),
                check: Stamped::conservative(BoundsCheckPolicy::Checked),
                len_source: HirLenSource::default(),
                bytes: AccessBytes::default(),
            }),
        )
    }

    /// `let x : ty = init;`
    fn decl(id: u32, ty: HirType, init: HirExpr) -> HirStmt {
        use axle_common::Mutability;
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(id),
                name: format!("v{id}"),
                ty,
                init: Some(init),
                mutability: Mutability::Mutable,
            }),
            Span::dummy(),
        )
    }

    fn stmt(e: HirExpr) -> HirStmt {
        HirStmt::new(HirStmtKind::Expression(e), Span::dummy())
    }

    /// `let view : ptr<i64> = (&slot) as ptr<i64>;`
    fn view_from_slot_addr(slot: u32) -> HirExpr {
        let addr = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::HeapOwned(Box::new(HirType::I64)),
            HirExprKind::AddrOf(Box::new(local_read(slot, HirType::I64))),
        );
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            ptr_to_i64(),
            HirExprKind::Cast(HirCastExpr {
                signedness: ScalarSignedness::default(),
                expr: Box::new(addr),
                to: ptr_to_i64(),
                kind: CastKind::Reinterpret,
                narrowing_fit: Default::default(),
            }),
        )
    }

    /// Run the pass over `body` and return the stamp of its first `Index`.
    fn stamped_index_in(body: &mut HirBlock) -> AccessBytes {
        struct FirstIndex(Option<AccessBytes>);
        impl HirVisit for FirstIndex {
            fn visit_expr(&mut self, e: &HirExpr) {
                if let HirExprKind::Index(i) = &e.kind {
                    if self.0.is_none() {
                        self.0 = Some(i.bytes);
                    }
                }
                axle_hir::visitor::walk_hir_expr(self, e);
            }
        }
        stamp_body(body);
        let mut probe = FirstIndex(None);
        axle_hir::visitor::walk_hir_block(&mut probe, body);
        probe.0.expect("the body holds an index access")
    }

    /// `let slot : i64 = …; let view : ptr<i64> = (&slot) as ptr<i64>; view[k]`
    /// — the address is a slot of an 8-byte scalar, so it is a multiple of 8
    /// whatever `k` is. This is the idiom a bit-reinterpretation is written in
    /// (`axle/numeric/ieee.axle` reaches its slot the same way).
    #[test]
    fn test_access_bytes_index_of_a_proven_aligned_pointer_states_the_alignment() {
        let mut body = HirBlock::new(
            vec![
                decl(1, HirType::I64, leaf(HirType::I64)),
                decl(2, ptr_to_i64(), view_from_slot_addr(1)),
                stmt(index_of(local_read(2, ptr_to_i64()), HirType::I64)),
            ],
            Span::dummy(),
        );
        assert_eq!(
            stamped_index_in(&mut body),
            AccessBytes::ReinterpretedAligned(ProvenAlign::Eight)
        );
    }

    /// `view[k].f` where `view[k]` carries a proven alignment: the field sits
    /// in bytes a raw pointer reached, so it keeps the unstated verdict and
    /// never becomes `Declared`.
    #[test]
    fn test_access_bytes_field_of_an_aligned_raw_index_is_reinterpreted() {
        let aligned_index = index_of(local_read(2, ptr_to_i64()), HirType::I64);
        let mut body = HirBlock::new(
            vec![
                decl(1, HirType::I64, leaf(HirType::I64)),
                decl(2, ptr_to_i64(), view_from_slot_addr(1)),
                stmt(field(aligned_index)),
            ],
            Span::dummy(),
        );
        assert_eq!(
            stamped_index_in(&mut body),
            AccessBytes::ReinterpretedAligned(ProvenAlign::Eight),
            "the receiver index is the aligned access the field projects out of"
        );
        struct FirstField(Option<AccessBytes>);
        impl HirVisit for FirstField {
            fn visit_expr(&mut self, e: &HirExpr) {
                if let HirExprKind::Field(f) = &e.kind {
                    if self.0.is_none() {
                        self.0 = Some(f.bytes);
                    }
                }
                axle_hir::visitor::walk_hir_expr(self, e);
            }
        }
        let mut probe = FirstField(None);
        axle_hir::visitor::walk_hir_block(&mut probe, &body);
        assert_eq!(probe.0, Some(AccessBytes::Reinterpreted));
    }

    /// The malloc-backed twin: a `ptr<u32>` decayed from a buffer this function
    /// allocated proves the element's four bytes, while the same access through
    /// an address held in an `i64` proves nothing.
    #[test]
    fn test_access_bytes_index_of_a_malloc_backed_pointer_states_the_element_size() {
        let buf_ty = HirType::Array {
            elem: Box::new(HirType::I8),
            size: ArraySize::Dynamic,
        };
        let words_ty = HirType::Ptr(Some(Box::new(HirType::U32)));
        let allocation = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            buf_ty.clone(),
            HirExprKind::NewArray(axle_hir::expr::HirNewArray {
                elem: HirType::I8,
                count: Box::new(leaf(HirType::I32)),
                strategy: axle_hir_core::verdict::HirAllocStrategy::LibcMalloc,
                count_proof: Box::default(),
                data_init: DataInit::default(),
                supersedes: None,
                confinement: Default::default(),
            }),
        );
        let decay = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            words_ty.clone(),
            HirExprKind::Cast(HirCastExpr {
                signedness: ScalarSignedness::default(),
                expr: Box::new(local_read(1, buf_ty)),
                to: words_ty.clone(),
                kind: CastKind::Reinterpret,
                narrowing_fit: Default::default(),
            }),
        );
        let mut body = HirBlock::new(
            vec![
                decl(1, buf_ty_of(), allocation),
                decl(2, words_ty.clone(), decay),
                stmt(index_of(local_read(2, words_ty), HirType::U32)),
            ],
            Span::dummy(),
        );
        assert_eq!(
            stamped_index_in(&mut body),
            AccessBytes::ReinterpretedAligned(ProvenAlign::Four)
        );
    }

    fn buf_ty_of() -> HirType {
        HirType::Array {
            elem: Box::new(HirType::I8),
            size: ArraySize::Dynamic,
        }
    }

    /// The twin: the same address computed as an integer, so nothing proves it
    /// — the access must state no alignment. Without this half the test above
    /// would pass for a rule that stamped every raw index.
    #[test]
    fn test_access_bytes_index_of_an_unproven_pointer_states_nothing() {
        let from_int = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            ptr_to_i64(),
            HirExprKind::Cast(HirCastExpr {
                signedness: ScalarSignedness::default(),
                expr: Box::new(local_read(1, HirType::I64)),
                to: ptr_to_i64(),
                kind: CastKind::Reinterpret,
                narrowing_fit: Default::default(),
            }),
        );
        let mut body = HirBlock::new(
            vec![
                decl(1, HirType::I64, leaf(HirType::I64)),
                decl(2, ptr_to_i64(), from_int),
                stmt(index_of(local_read(2, ptr_to_i64()), HirType::I64)),
            ],
            Span::dummy(),
        );
        assert_eq!(stamped_index_in(&mut body), AccessBytes::Reinterpreted);
    }

    /// A write demotes the binding: the proof held for the value its initialiser
    /// produced, and a later store replaces that value. The demotion
    /// `index_signedness` rests on, applied to the pointer's address.
    #[test]
    fn test_access_bytes_index_after_a_reassignment_states_nothing() {
        let reassign = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            ptr_to_i64(),
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(2)),
                value: Box::new(local_read(2, ptr_to_i64())),
            }),
        );
        let mut body = HirBlock::new(
            vec![
                decl(1, HirType::I64, leaf(HirType::I64)),
                decl(2, ptr_to_i64(), view_from_slot_addr(1)),
                stmt(reassign),
                stmt(index_of(local_read(2, ptr_to_i64()), HirType::I64)),
            ],
            Span::dummy(),
        );
        assert_eq!(stamped_index_in(&mut body), AccessBytes::Reinterpreted);
    }

    fn raw_int_pointer() -> HirExpr {
        local(HirType::Ptr(Some(Box::new(HirType::I32))))
    }

    fn call_result(ty: HirType) -> HirExpr {
        expr(
            ty,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(0)),
                args: Vec::new(),
                callee_span: Span::dummy(),
                effect: CallEffect::default(),
            }),
        )
    }

    /// `(*p)[k]`: the element's storage is the pointee's, whatever the element
    /// type says, so the chain through `*p` decides.
    #[test]
    fn test_access_bytes_index_of_a_dereferenced_raw_pointer_is_reinterpreted() {
        assert_eq!(
            stamped(index(deref(raw_int_pointer()))),
            AccessBytes::Reinterpreted
        );
    }

    /// A borrow keeps its promises, so indexing through `*b` states the declared bytes.
    #[test]
    fn test_access_bytes_index_of_a_dereferenced_borrow_is_declared() {
        let borrowed = local(HirType::Borrow(Box::new(class())));
        assert_eq!(stamped(index(deref(borrowed))), AccessBytes::Declared);
    }

    /// A tuple element of a value reached through a raw pointer addresses the
    /// same bytes as that value.
    #[test]
    fn test_access_bytes_field_of_a_tuple_element_through_a_raw_pointer_is_reinterpreted() {
        let element = expr(
            class(),
            HirExprKind::TupleAccess {
                base: Box::new(deref(raw_pointer_to_a_class())),
                index: 0,
            },
        );
        assert_eq!(stamped(field(element)), AccessBytes::Reinterpreted);
    }

    /// A field of a field reached through a raw pointer inherits the raw verdict
    /// of its receiver.
    #[test]
    fn test_access_bytes_field_of_a_raw_field_is_reinterpreted() {
        assert_eq!(
            stamped(field(field(deref(raw_pointer_to_a_class())))),
            AccessBytes::Reinterpreted
        );
    }

    /// A call's result has storage of its own, whatever pointer it was computed from.
    #[test]
    fn test_access_bytes_field_of_a_call_result_is_declared() {
        assert_eq!(stamped(field(call_result(class()))), AccessBytes::Declared);
    }
}
