//! Keys for the per-block CSE caches held on [`super::emit_state::BlockCaches`]
//! — identity-based lookup structs for cast / arithmetic / GEP
//! common-subexpression elimination. Kept here (rather than alongside
//! the per-function state structs in `emit_state`) so each file owns
//! one responsibility; the lowering sites reach them through the `ctx`
//! re-exports (`cache_api`, `ops::arith`, `mem::index::*`).

/// Key for the per-block cast CSE cache. `op_tag` distinguishes the
/// cast opcode — `sext` vs `zext` at the GEP-index widening site, so a
/// `zext`ed non-negative index and a `sext`ed signed one never share a
/// cache slot. `src_id` is the SSA `LLVMValueRef` of the cast source;
/// `dst_width` is the destination integer width in bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct CastCacheKey {
    pub op_tag: u8,
    pub src_id: u64,
    pub dst_width: u32,
}

impl CastCacheKey {
    /// Sign-extend opcode tag (`build_int_s_extend`).
    pub(crate) const SEXT: u8 = 0;
    /// Zero-extend opcode tag (`build_int_z_extend`) — chosen at the
    /// GEP-index widening site when the index is provably non-negative.
    pub(crate) const ZEXT: u8 = 1;
}

/// Key for the per-block arithmetic CSE cache. `op_tag` is the
/// compiler-generated discriminant of [`axle_hir::ArithOp`] (via
/// [`std::mem::discriminant`]) so a new `ArithOp` variant gets a
/// fresh tag automatically — no hand-maintained table to keep in
/// sync. `lhs_id` / `rhs_id` are SSA pointer-identity
/// (`LLVMValueRef as u64`); `u64` (not `usize`) keeps the keys
/// 64-bit on 32-bit hosts so the cache stays sound regardless of
/// host pointer width.
///
/// **ABA safety.** Reusing a raw `LLVMValueRef` as the identity is
/// only sound because LLVM never recycles an SSA value pointer
/// *within the same basic block*, and the cache is cleared on every
/// block rotation by
/// [`crate::hir_codegen::ctx::BlockCacheRegistry::rotate_for_new_block`].
/// Any future change that lets cache entries cross BB boundaries
/// must add a generation counter alongside the `_id` fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct ArithCacheKey {
    pub op_tag: std::mem::Discriminant<axle_hir::ArithOp>,
    pub lhs_id: u64,
    pub rhs_id: u64,
}

impl ArithCacheKey {
    /// Build a cache key from `(op, lhs_id, rhs_id)`.
    pub(in crate::hir_codegen) fn for_op(op: axle_hir::ArithOp, lhs_id: u64, rhs_id: u64) -> Self {
        Self {
            op_tag: std::mem::discriminant(&op),
            lhs_id,
            rhs_id,
        }
    }
}

/// Key for the per-block GEP CSE cache. Identity-based — two GEPs
/// with the same `(base, index, elem_ty, shape)` produce the same
/// SSA pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct GepCacheKey {
    pub base: u64,
    /// For array index GEPs this is the SSA value-ref of the index
    /// expression. For struct/tuple field GEPs (`struct_field == true`)
    /// it is the literal field index — those are u32 constants, so
    /// reusing the same field name in the same block must hit the
    /// cache regardless of how the index was first lowered.
    pub index: u64,
    pub elem_ty: u64,
    /// `true` for the two-index `[0, i]` shape used by
    /// fixed-length arrays; `false` for the flat `[i]` shape used
    /// by every other pointer wrapper. Distinct shapes don't share
    /// cache entries even if `base`/`index`/`elem_ty` line up.
    pub two_index: bool,
    /// Distinguishes struct-field GEPs (`build_struct_gep`) from
    /// array index GEPs (`build_in_bounds_gep`). Without this flag a
    /// struct field index `1` would alias with an array index whose
    /// SSA value-ref happens to be `1` (vanishingly unlikely, but
    /// the LLVM ops are different shapes — keep separate cache
    /// slots).
    pub struct_field: bool,
    /// `true` for a prefetch's address, which is emitted **without**
    /// `inbounds`. The two are different values for the same base and
    /// index, and sharing one entry would hand a hint the stronger claim
    /// it deliberately does not make — or hand a real access the weaker
    /// one, costing the folding `inbounds` buys.
    pub hint: bool,
}
