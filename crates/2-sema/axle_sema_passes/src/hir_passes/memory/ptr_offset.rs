//! `(p as i64 + k) as ptr<T>` folded into one in-bounds byte GEP.
//!
//! A byte offset typed as a pointer arithmetic spells an integer round trip —
//! `ptrtoint` the base, add `k`, `inttoptr` the sum — and the result is a
//! pointer LLVM cannot relate to the one it came from: every access through it
//! blocks the alias analysis, the hoisting and the vectoriser, for an address
//! that could have been formed from the base pointer directly. `ptr<T>` already
//! lowers to an opaque LLVM `ptr`, so there is nothing to change about the type:
//! the fix is to stop spelling the offset as an integer at all.
//!
//! This pass recognises the chain and rewrites it, in sema, into the address
//! `base + k` bytes:
//!
//! ```text
//! AddrOf(Index { receiver: (base as ptr<i8>), idx: k, check: Waived })
//! ```
//!
//! The `Reinterpret` to `ptr<i8>` is a no-op under opaque pointers; the `Index`
//! fixes the stride at one byte; the `AddrOf` asks for the address rather than
//! the load. Codegen already lowers exactly that through
//! `axle_codegen_lowering/src/mem/index/gep.rs` as `getelementptr inbounds i8, ptr %base,
//! i64 %k` (CONV-001: sema decides, the back end transcribes).
//!
//! Entry: `run`, in the post-check schedule after every transform that rewrites
//! arithmetic. Exit: a `Reinterpret(int → ptr)` whose integer operand is
//! `ptrtoint(p)` with an additive byte offset replaced by the node above.
//!
//! # What this does not promise
//!
//! A `Reinterpret` that is not part of such a chain keeps its `inttoptr`:
//! `addr as ptr<T>` on an integer that never came from a pointer is the author
//! asking for an address, and it stays legal. And the pass does not drive the
//! program's `inttoptr` count to zero — most of them carry an address in an
//! `i64` field (a library's `Mem`-style API), which the compiler never sees as
//! a pointer at all. The compiler stops *manufacturing* the round trip from a
//! plain offset; that is the whole of the claim.
//!
//! # The in-bounds claim, stated
//!
//! The folded address is emitted as a `getelementptr inbounds`, through
//! [`BoundsCheckPolicy::Waived`]. That is the honest policy for it: the chain is
//! only spellable inside `unsafe` (the raw-pointer cast gate), so the author has
//! signed for the offset staying inside the base's allocation — and `Elided`
//! would claim a proof sema never made. It is deliberately *not* the claim the
//! unfolded form makes: `inttoptr(ptrtoint(p) + k)` asserts nothing about the
//! range, so a program that forms an out-of-bounds address and never
//! dereferences it is one this fold changes. The fold accepts that, and the
//! `unsafe` gate the author already passed is what carries it.

use axle_diagnostics::Span;
use axle_hir_core::ops::{ArithOp, CastKind};
use axle_hir_core::stamp::{PassId, Reason, Stamped};
use axle_hir_core::ty::{HirType, ScalarSignedness};
use axle_hir_core::verdict::{AccessBytes, BoundsCheckPolicy, HirLenSource, IndexSignedness};

use axle_hir::build::{refresh_subtree_ids, NodeBuilder};
use axle_hir::expr::{HirCastExpr, HirExpr, HirExprKind, HirIndexExpr};
use axle_hir::program::{HirProgram, NodeIdAllocator};
use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};

/// Rewrite every foldable pointer-offset round trip across the program's
/// function and lambda bodies.
pub(crate) fn run(program: &mut HirProgram) {
    let mut ids = program.take_node_id_allocator();
    {
        let mut pass = Folder { ids: &mut ids };
        pass.visit_program(program);
    }
    program.restore_node_id_allocator(ids);
}

struct Folder<'a> {
    ids: &'a mut NodeIdAllocator,
}

impl NodeBuilder for Folder<'_> {
    fn node_ids(&mut self) -> &mut NodeIdAllocator {
        self.ids
    }
}

impl HirVisitMut for Folder<'_> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        // Bottom-up: the chain is recognised on the outer cast, so its operands
        // are settled first (and a nested offset access has already been folded).
        walk_hir_expr_mut(self, expr);

        let Some((base, offset)) = peel_round_trip(expr) else {
            return;
        };
        let signedness = offset.map_or_else(IndexSignedness::default, offset_signedness);
        let span = expr.span;
        let result_ty = expr.ty.clone();
        // The operands are re-materialised, not moved: their nodes are about to
        // be dropped with the chain, and a copy that reuses an id would alias a
        // node this rewrite no longer holds — the duplicate the well-formedness
        // oracle rejects and the collision an id-keyed table answers wrongly.
        let base = self.copy(base);
        let offset = offset
            .map(|e| self.copy(e))
            .unwrap_or_else(|| self.byte_offset_zero(span));
        let window = ByteWindow {
            base,
            offset,
            signedness,
        };
        *expr = self.byte_address(span, result_ty, window);
    }
}

/// The pieces of `&(base as ptr<i8>)[offset]`, copied out of the folded chain.
struct ByteWindow {
    base: HirExpr,
    offset: HirExpr,
    signedness: IndexSignedness,
}

impl Folder<'_> {
    /// `base as ptr<i8>` — the receiver whose element stride is one byte, so the
    /// `Index` adds the offset as a byte count and needs no element-size scaling.
    fn byte_receiver(&mut self, span: Span, base: HirExpr) -> HirExpr {
        let to = HirType::Ptr(Some(Box::new(HirType::I8)));
        self.build_expr(
            span,
            to.clone(),
            HirExprKind::Cast(HirCastExpr {
                signedness: ScalarSignedness::default(),
                expr: Box::new(base),
                to,
                kind: CastKind::Reinterpret,
                narrowing_fit: Default::default(),
            }),
        )
    }

    /// `&(base as ptr<i8>)[offset]` — the address `base + offset` bytes, typed as
    /// the pointer the folded cast named.
    fn byte_address(&mut self, span: Span, result_ty: HirType, window: ByteWindow) -> HirExpr {
        let ByteWindow {
            base,
            offset,
            signedness,
        } = window;
        let receiver = self.byte_receiver(span, base);
        let index = self.build_expr(
            span,
            HirType::I8,
            HirExprKind::Index(HirIndexExpr {
                receiver: Box::new(receiver),
                idx: Box::new(offset),
                idx_signedness: signedness,
                // The author signed for the offset's range under the `unsafe`
                // block the raw-pointer cast already requires; sema proved
                // nothing here, and says so.
                check: Stamped::new(
                    BoundsCheckPolicy::Waived,
                    PassId::Lowering,
                    Reason::AuthorWaived,
                ),
                len_source: HirLenSource::Unknown,
                // A byte window reached through a raw pointer states nothing
                // about the bytes it covers (`ptr<T>` is the reinterpretation
                // tool), which is the conservative default.
                bytes: AccessBytes::default(),
            }),
        );
        self.build_expr(span, result_ty, HirExprKind::AddrOf(Box::new(index)))
    }

    /// The `0` offset of a chain that casts the base pointer itself, typed `i64`
    /// so the `Index` is widened by nothing.
    fn byte_offset_zero(&mut self, span: Span) -> HirExpr {
        self.build_expr(span, HirType::I64, HirExprKind::IntLiteral(0))
    }

    /// A copy of a source subtree with every node id replaced by a fresh one —
    /// the same renumbering `gather_prefetch` does for the same reason.
    fn copy(&mut self, src: &HirExpr) -> HirExpr {
        let mut out = src.clone();
        refresh_subtree_ids(&mut out, self.ids);
        out
    }
}

/// The base pointer and the additive byte offset of a `Reinterpret(int → ptr)`
/// round trip, or `None` when `expr` is not one.
///
/// `None` covers both a cast that is not a pointer reinterpretation (a bare
/// `ptr → i64`, an `i64` widening) and a pointer reinterpretation whose integer
/// operand never came from a pointer (`addr as ptr<T>` with `addr` a plain
/// `i64`) — the escape hatch the fold must leave alone.
fn peel_round_trip(expr: &HirExpr) -> Option<(&HirExpr, Option<&HirExpr>)> {
    let HirExprKind::Cast(outer) = &expr.kind else {
        return None;
    };
    if outer.kind != CastKind::Reinterpret || !matches!(&outer.to, HirType::Ptr(_)) {
        return None;
    }
    split_offset(&outer.expr)
}

/// Split `ptrtoint(p) [+ k]` into `p` and the byte offset, or `None`.
///
/// Only a top-level `+` is considered: `k` must be an offset *added* to the
/// base, not a second pointer-derived term, and the base cast may be either
/// operand of the commutative `Add`. A chain that computes the offset through
/// several adds (`… + a + b`) is left alone — folding it would have to rebuild
/// an integer expression the tree no longer holds, and the canonical idiom this
/// serves is a single offset.
fn split_offset(int_expr: &HirExpr) -> Option<(&HirExpr, Option<&HirExpr>)> {
    if let Some(base) = ptr_to_int_operand(int_expr) {
        return Some((base, None));
    }
    let HirExprKind::ArithBinary(b) = &int_expr.kind else {
        return None;
    };
    if b.op != ArithOp::Add || !is_pointer_width(&b.unified_ty) {
        return None;
    }
    if let Some(base) = ptr_to_int_operand(&b.lhs) {
        return Some((base, Some(&*b.rhs)));
    }
    if let Some(base) = ptr_to_int_operand(&b.rhs) {
        return Some((base, Some(&*b.lhs)));
    }
    None
}

/// The pointer operand of a `Reinterpret(ptr → int)` cast — the half of the
/// round trip that carries the provenance, or `None` for any other shape.
fn ptr_to_int_operand(expr: &HirExpr) -> Option<&HirExpr> {
    let HirExprKind::Cast(c) = &expr.kind else {
        return None;
    };
    let from_pointer = matches!(&c.expr.ty, HirType::Ptr(_));
    (c.kind == CastKind::Reinterpret && from_pointer && is_pointer_width(&c.to)).then_some(&*c.expr)
}

/// Whether `ty` is an integer as wide as a pointer.
///
/// A narrower integer in the chain truncates the address on the way through
/// (`p as i32`), which the byte GEP would silently not do; the unfolded form
/// keeps that truncation, so a narrower chain is not a round trip this fold may
/// replace.
fn is_pointer_width(ty: &HirType) -> bool {
    matches!(ty, HirType::I64 | HirType::U64)
}

/// How the byte offset widens to the index width.
///
/// The addition coerced the offset to the unified type by *its own* signedness,
/// so an unsigned narrow offset (`u8`, `u32`) zero-extends there; the `Index`
/// must widen it the same way or an offset with the high bit set would become a
/// negative displacement.
fn offset_signedness(offset: &HirExpr) -> IndexSignedness {
    match offset.ty {
        HirType::U8 | HirType::U16 | HirType::U32 | HirType::U64 => IndexSignedness::KnownNonNeg,
        _ => IndexSignedness::Signed,
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId};
    use axle_hir_core::ops::{ArithOp, CastKind};
    use axle_hir_core::ty::{HirType, ScalarSignedness};

    use axle_hir::expr::{HirArithBinary, HirCastExpr, HirExpr, HirExprKind};
    use axle_hir::program::{HirFunction, HirProgram};
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

    use super::*;

    /// A chain `(p as i64 + k) as ptr<T>` where `p` is a `ptr<i32>` local and `k`
    /// an `i64` local — the canonical idiom the fold exists for.
    fn round_trip_chain(offset: Option<HirExpr>) -> HirExpr {
        let ptr_i32 = HirType::Ptr(Some(Box::new(HirType::I32)));
        let base = HirExpr::new(
            HirNodeId::new(1),
            Span::dummy(),
            ptr_i32.clone(),
            HirExprKind::Local(LocalId::new(0)),
        );
        let as_int = HirExpr::new(
            HirNodeId::new(2),
            Span::dummy(),
            HirType::I64,
            HirExprKind::Cast(HirCastExpr {
                signedness: ScalarSignedness::default(),
                expr: Box::new(base),
                to: HirType::I64,
                kind: CastKind::Reinterpret,
                narrowing_fit: Default::default(),
            }),
        );
        let int_expr = match offset {
            Some(k) => HirExpr::new(
                HirNodeId::new(3),
                Span::dummy(),
                HirType::I64,
                HirExprKind::ArithBinary(HirArithBinary {
                    div: Default::default(),
                    signedness: ScalarSignedness::default(),
                    op: ArithOp::Add,
                    lhs: Box::new(as_int),
                    rhs: Box::new(k),
                    unified_ty: HirType::I64,
                    exactness: Default::default(),
                }),
            ),
            None => as_int,
        };
        HirExpr::new(
            HirNodeId::new(4),
            Span::dummy(),
            ptr_i32,
            HirExprKind::Cast(HirCastExpr {
                signedness: ScalarSignedness::default(),
                expr: Box::new(int_expr),
                to: HirType::Ptr(Some(Box::new(HirType::I32))),
                kind: CastKind::Reinterpret,
                narrowing_fit: Default::default(),
            }),
        )
    }

    fn offset_local() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(9),
            Span::dummy(),
            HirType::I64,
            HirExprKind::Local(LocalId::new(1)),
        )
    }

    /// Run the pass over a program whose single function returns `expr`, and
    /// return the resulting expression.
    fn fold(expr: HirExpr) -> HirExpr {
        let mut program = HirProgram::new();
        program.push_function(HirFunction {
            name: "f".into(),
            return_type: expr.ty.clone(),
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Return(Some(expr)), Span::dummy())],
                Span::dummy(),
            ),
            ..Default::default()
        });
        run(&mut program);
        match &program.functions[0].body.stmts[0].kind {
            HirStmtKind::Return(Some(e)) => e.clone(),
            other => panic!("expected a return, got {other:?}"),
        }
    }

    /// The canonical chain becomes the byte address: `AddrOf(Index<i8>{ … })`,
    /// whose receiver is the base reinterpreted to `ptr<i8>`.
    #[test]
    fn test_ptr_offset_round_trip_folds_to_a_byte_address() {
        let folded = fold(round_trip_chain(Some(offset_local())));
        let HirExprKind::AddrOf(inner) = &folded.kind else {
            panic!("expected an AddrOf, got {:?}", folded.kind);
        };
        let HirExprKind::Index(i) = &inner.kind else {
            panic!("expected an Index under the AddrOf, got {:?}", inner.kind);
        };
        assert!(
            matches!(
                &i.receiver.ty,
                HirType::Ptr(Some(p)) if matches!(**p, HirType::I8)
            ),
            "the receiver must be a `ptr<i8>` so the stride is one byte"
        );
        assert!(
            matches!(
                i.receiver.kind,
                HirExprKind::Cast(HirCastExpr {
                    kind: CastKind::Reinterpret,
                    ..
                })
            ),
            "the base is reinterpreted to `ptr<i8>`, a no-op under opaque pointers"
        );
        assert!(
            matches!(i.idx.kind, HirExprKind::Local(_)),
            "the offset is the added operand, unchanged"
        );
        assert_eq!(
            folded.ty,
            HirType::Ptr(Some(Box::new(HirType::I32))),
            "the folded node keeps the pointer type the cast named"
        );
    }

    /// The plan's offset may be absent: `(p as i64) as ptr<T>` folds to a
    /// zero-byte address rather than being refused.
    #[test]
    fn test_ptr_offset_round_trip_without_an_offset_folds_to_zero() {
        let folded = fold(round_trip_chain(None));
        let HirExprKind::AddrOf(inner) = &folded.kind else {
            panic!("expected an AddrOf, got {:?}", folded.kind);
        };
        let HirExprKind::Index(i) = &inner.kind else {
            panic!("expected an Index, got {:?}", inner.kind);
        };
        assert!(
            matches!(i.idx.kind, HirExprKind::IntLiteral(0)),
            "no offset means a zero byte offset"
        );
    }

    /// A bare `ptr → i64` cast is not the round trip and must survive — the
    /// escape hatch the fold exists to leave alone.
    #[test]
    fn test_bare_ptr_to_int_cast_is_not_folded() {
        let base = HirExpr::new(
            HirNodeId::new(1),
            Span::dummy(),
            HirType::Ptr(Some(Box::new(HirType::I32))),
            HirExprKind::Local(LocalId::new(0)),
        );
        let as_int = HirExpr::new(
            HirNodeId::new(2),
            Span::dummy(),
            HirType::I64,
            HirExprKind::Cast(HirCastExpr {
                signedness: ScalarSignedness::default(),
                expr: Box::new(base),
                to: HirType::I64,
                kind: CastKind::Reinterpret,
                narrowing_fit: Default::default(),
            }),
        );
        let folded = fold(as_int);
        assert!(
            matches!(folded.kind, HirExprKind::Cast(_)),
            "a `ptr → int` cast alone is not a round trip — got {:?}",
            folded.kind
        );
    }

    /// `addr as ptr<T>` on a plain `i64` keeps its `inttoptr`: the integer never
    /// came from a pointer, so there is no base to offset from.
    #[test]
    fn test_int_to_ptr_on_a_plain_integer_is_not_folded() {
        let addr = HirExpr::new(
            HirNodeId::new(1),
            Span::dummy(),
            HirType::I64,
            HirExprKind::Local(LocalId::new(0)),
        );
        let cast = HirExpr::new(
            HirNodeId::new(2),
            Span::dummy(),
            HirType::Ptr(Some(Box::new(HirType::I32))),
            HirExprKind::Cast(HirCastExpr {
                signedness: ScalarSignedness::default(),
                expr: Box::new(addr),
                to: HirType::Ptr(Some(Box::new(HirType::I32))),
                kind: CastKind::Reinterpret,
                narrowing_fit: Default::default(),
            }),
        );
        let folded = fold(cast);
        assert!(
            matches!(folded.kind, HirExprKind::Cast(_)),
            "an `i64 → ptr` cast of a non-pointer keeps its `inttoptr` — got {:?}",
            folded.kind
        );
    }

    /// An unsigned narrow offset zero-extends in the addition, so the byte index
    /// must zero-extend too — a `u32` with the high bit set is a large forward
    /// displacement, never a negative one.
    #[test]
    fn test_ptr_offset_unsigned_narrow_offset_widens_without_sign() {
        let mut offset = offset_local();
        offset.ty = HirType::U32;
        let folded = fold(round_trip_chain(Some(offset)));
        let HirExprKind::AddrOf(inner) = &folded.kind else {
            panic!("expected an AddrOf, got {:?}", folded.kind);
        };
        let HirExprKind::Index(i) = &inner.kind else {
            panic!("expected an Index, got {:?}", inner.kind);
        };
        assert_eq!(i.idx_signedness, IndexSignedness::KnownNonNeg);
    }

    /// A chain through a narrower integer truncates the address; the byte GEP
    /// would not, so the chain keeps its `inttoptr`.
    #[test]
    fn test_ptr_offset_chain_through_a_narrow_integer_is_not_folded() {
        let mut chain = round_trip_chain(None);
        let HirExprKind::Cast(outer) = &mut chain.kind else {
            panic!("the chain is a cast");
        };
        let HirExprKind::Cast(inner) = &mut outer.expr.kind else {
            panic!("the integer operand is the ptr-to-int cast");
        };
        inner.to = HirType::I32;
        let folded = fold(chain);
        assert!(
            matches!(folded.kind, HirExprKind::Cast(_)),
            "a truncating round trip is not a plain offset — got {:?}",
            folded.kind
        );
    }

    /// The fold is idempotent: what it produces is not itself a round trip, so a
    /// second run leaves it alone.
    #[test]
    fn test_ptr_offset_fold_is_idempotent() {
        let once = fold(round_trip_chain(Some(offset_local())));
        let twice = fold(once.clone());
        assert_eq!(
            format!("{:?}", twice.kind),
            format!("{:?}", once.kind),
            "a second run must not reshape the folded address"
        );
    }

    /// Every node the fold emits carries a fresh id — the renumbering the
    /// id-keyed HIR tables require.
    #[test]
    fn test_ptr_offset_emits_distinct_node_ids() {
        let mut program = HirProgram::new();
        program.push_function(HirFunction {
            name: "f".into(),
            return_type: HirType::Ptr(Some(Box::new(HirType::I32))),
            body: HirBlock::new(
                vec![HirStmt::new(
                    HirStmtKind::Return(Some(round_trip_chain(Some(offset_local())))),
                    Span::dummy(),
                )],
                Span::dummy(),
            ),
            ..Default::default()
        });
        run(&mut program);
        let dupes = axle_hir::integrity::duplicate_node_ids(&program);
        assert!(
            dupes.is_empty(),
            "the fold must not alias node ids: {dupes:?}"
        );
    }
}
