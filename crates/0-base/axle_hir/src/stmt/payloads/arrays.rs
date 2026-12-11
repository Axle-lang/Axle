//! Bulk array statement payloads: fill, copy and move, each with the bounds verdict sema stamps.

use crate::expr::{HirExpr, HirLenSource, HirRangeBinary};
use crate::ty::HirType;

/// `for i of lo..hi { dst[i] = fill; }` payload — a memset idiom. The
/// pass that synthesises this stmt (`axle_sema_passes::hir_passes::array_idioms`)
/// guarantees:
///   * `dst.ty` is pointer-like and `elem_ty == dst.ty.peel_indexable()`.
///   * the memset byte is settled in `fill_byte` — either a
///     byte-replicable constant ([`FillByte::Const`]) or a loop-invariant
///     runtime value over a single-byte element ([`FillByte::Runtime`]).
///   * `range.lo` / `range.hi` do not reference any local that was
///     introduced inside the original loop body — the bounds are
///     hoistable to the loop preheader.
///
/// `value` keeps the original assignment RHS so the HIR walkers descend
/// into it (analyses, ownership); codegen reads the settled byte off
/// `fill_byte`, never re-deriving it from `value` (CONV-001).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirArrayFillStmt {
    pub dst: HirExpr,
    pub elem_ty: HirType,
    pub range: HirRangeBinary,
    pub value: HirExpr,
    /// The memset byte source, settled by the synthesiser. Codegen
    /// reads this field directly instead of re-running
    /// `axle_hir::array_fill::extract_fill_byte` at lowering time.
    pub fill_byte: FillByte,
}

/// Source of the byte `@llvm.memset` writes for a [`HirArrayFillStmt`].
///
/// The synthesiser proves the fill is memset-able before choosing a
/// variant; codegen only reads it (CONV-001):
///   * [`Self::Const`] — the element's storage bytes are a proven tiling
///     of one constant byte (`extract_fill_byte`), passed straight to the
///     memset as a constant `i8` operand.
///   * [`Self::Runtime`] — a single-byte element (`storage_byte_size ==
///     1`) filled with a loop-invariant, side-effect-free value; codegen
///     evaluates the carried expression once and feeds it as the runtime
///     `i8` memset operand. A multi-byte element cannot be memset from one
///     runtime byte, so it never reaches this variant.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub enum FillByte {
    /// A statically-known replicated byte.
    Const(u8),
    /// A loop-invariant runtime byte for a single-byte element, carrying
    /// the expression codegen lowers once to the memset operand.
    Runtime(HirExpr),
}

/// `for i of lo..hi { dst[i] = src[i]; }` payload — a memcpy idiom.
/// Sema's synthesiser guarantees `dst.ty` and `src.ty` are both
/// indexable buffers, `elem_ty == dst.ty.peel_indexable()`, and that
/// `dst` / `src` denote distinct buffers wherever statically
/// observable; codegen still rejects same-SSA-pointer cases at
/// emission time as a defensive guard. Whether the range lies inside both
/// buffers is [`Self::bounds`]: proven, or checked before the copy.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirArrayCopyStmt {
    pub dst: HirExpr,
    pub src: HirExpr,
    pub elem_ty: HirType,
    pub range: HirRangeBinary,
    /// Lowering shape sema picked for the copy. `Inline { bytes }`
    /// when sema proved a static byte count below
    /// `axle_common::limits::MEMCPY_INLINE_MAX_BYTES` so codegen
    /// routes through `@llvm.memcpy.inline` ; `RuntimeIntrinsic`
    /// otherwise (dynamic count, large count, or non-primitive
    /// element whose storage size sema can't fold).
    pub lower_mode: ArrayBulkMode,
    /// Whether the copied range is proven inside both buffers or must be
    /// checked against their lengths before the copy.
    pub bounds: BulkBounds,
}

/// What stands for the per-element guards a bulk copy replaced.
///
/// The loop it replaces checked each index and stopped the program at the
/// first one past either buffer. A copy checked once before it stops the
/// program on the same input — before copying anything rather than after the
/// in-range prefix, a difference no program can observe once it has stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum BulkBounds {
    /// The range is proven inside both buffers; nothing is checked.
    Proven,
    /// The range is checked against both lengths, read where these sources
    /// say — the ones the guards it replaces read.
    Checked {
        /// Where the destination's element count lives.
        dst_len: HirLenSource,
        /// Where the source's element count lives.
        src_len: HirLenSource,
    },
}

/// Lowering shape for a bulk memory operation (`ArrayCopy`).
///
/// `Inline { bytes }` routes through `@llvm.memcpy.inline` (LLVM
/// guarantees expansion to a fixed load+store sequence) ;
/// `RuntimeIntrinsic` falls back to `@llvm.memcpy` where LLVM's
/// own heuristics pick the form.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ArrayBulkMode {
    /// Static byte count `bytes ∈ 1..=MEMCPY_INLINE_MAX_BYTES`.
    Inline { bytes: u32 },
    /// Dynamic count, zero count, or count above the inline cap.
    RuntimeIntrinsic,
}

/// `for i of lo..hi { a[i + dst_offset] = a[i + src_offset]; }` — a
/// same-array affine index shift recognised by sema's
/// `hir_passes::array_idioms` pass and codegen-lowered to a single
/// `@llvm.memmove` call.
///
/// `dst` and `src` are guaranteed by the synthesiser to denote the
/// **identical** buffer (a bare local, `Cast` peeled, shared by both
/// receivers) — there is no `ArrayBulkMode` lowering choice the way
/// `ArrayCopy` has, because LLVM has no `@llvm.memmove.inline`
/// intrinsic; every move routes through the runtime `@llvm.memmove`.
///
/// The synthesiser only settles this variant for `dst_offset <
/// src_offset` — the one direction under which the loop's original
/// sequential iteration (ascending, unit step) is provably equivalent
/// to `memmove`'s "read everything, then write everything" contract.
/// The opposite direction is a self-cascading write (each iteration
/// can re-read a cell an earlier iteration already overwrote) with no
/// bulk-op equivalent, so it is never rewritten.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirArrayMoveStmt {
    pub dst: HirExpr,
    pub src: HirExpr,
    pub elem_ty: HirType,
    pub range: HirRangeBinary,
    /// Compile-time offset added to the induction value for the
    /// destination index (`dst[i + dst_offset]`).
    pub dst_offset: i64,
    /// Compile-time offset added to the induction value for the
    /// source index (`src[i + src_offset]`). Always `> dst_offset`.
    pub src_offset: i64,
}
