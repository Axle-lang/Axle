//! Labels of reference counting and the ownership transitions (`own`, `Shared`, `Weak`, `HeapOwned`).

pub const LL_REFCOUNT_INC: &str = "rc.inc";
pub const LL_REFCOUNT_DEC: &str = "rc.dec";
pub const LL_REFCOUNT_IS_ZERO: &str = "rc.is_zero";
pub const LL_REFCOUNT_AT_MOST_LAST: &str = "rc.dec.at_most_last";
pub const LL_REFCOUNT_DROP_BB: &str = "rc.drop";
pub const LL_REFCOUNT_END_BB: &str = "rc.end";
pub const LL_REFCOUNT_DTOR_CALL: &str = "rc.dtor.call";
pub const LL_REFCOUNT_FREE_CALL: &str = "rc.shared.free";

// ── inlined strong-count atomicrmw (alloc/refcount/) ───────────────────────
// The `strong` field sits at offset 0 of the shared header, so the header
// pointer (`user_ptr - SHARED_HEADER_SIZE`) IS the i32 strong-field pointer.
pub const LL_REFCOUNT_STRONG_GEP: &str = "rc.strong.gep";
pub const LL_REFCOUNT_INC_NULL_CMP: &str = "rc.inc.null";
pub const LL_REFCOUNT_INC_DO_BB: &str = "rc.inc.do";
pub const LL_REFCOUNT_INC_CONT_BB: &str = "rc.inc.cont";
pub const LL_REFCOUNT_INC_OVF_CMP: &str = "rc.inc.ovf";
pub const LL_REFCOUNT_INC_OVF_PANIC: &str = "rc.inc.ovf.panic";
pub const LL_REFCOUNT_INC_OVF_OK: &str = "rc.inc.ovf.ok";
pub const LL_REFCOUNT_INC_OVF_ABORT: &str = "rc.inc.ovf.abort";
pub const LL_REFCOUNT_DEC_NULL_CMP: &str = "rc.dec.null";
pub const LL_REFCOUNT_DEC_DO_BB: &str = "rc.dec.do";
pub const LL_REFCOUNT_DEC_CONT_BB: &str = "rc.dec.cont";
pub const LL_REFCOUNT_DEC_UF_CMP: &str = "rc.dec.underflow";
pub const LL_REFCOUNT_DEC_UF_PANIC: &str = "rc.dec.uf.panic";
pub const LL_REFCOUNT_DEC_UF_OK: &str = "rc.dec.uf.ok";
pub const LL_REFCOUNT_DEC_UF_ABORT: &str = "rc.dec.uf.abort";
pub const LL_REFCOUNT_IS_LAST_PHI: &str = "rc.dec.is_last";

// ── own ↔ Shared<T> transitions (alloc/transitions.rs) ───────────────────────
pub const LL_SHARE_WRAP_FREE: &str = "share.wrap.free";
pub const LL_TRY_UNWRAP_UNIQUE_BB: &str = "unwrap.unique";
pub const LL_TRY_UNWRAP_SHARED_BB: &str = "unwrap.shared";
pub const LL_TRY_UNWRAP_END_BB: &str = "unwrap.end";
pub const LL_TRY_UNWRAP_SHARED_FREE: &str = "unwrap.shared.free";
pub const LL_TRY_UNWRAP_RESULT: &str = "unwrap.result";

// ── Weak<T> transitions (alloc/transitions.rs) ───────────────────────────────
pub const LL_DOWNGRADE: &str = "weak.downgrade";
pub const LL_UPGRADE: &str = "weak.upgrade";
pub const LL_WEAK_DEC: &str = "weak.dec";

// ── HeapOwned object scope-exit drop (alloc/free.rs) ─────────────────────────
pub const LL_DROP_OWNED_IS_NULL: &str = "drop.own.is_null";
pub const LL_DROP_OWNED_DO_BB: &str = "drop.own.do";
pub const LL_DROP_OWNED_END_BB: &str = "drop.own.end";
/// Tier-aware array-buffer scope-exit free (`huge_free(base, size)`).
pub const LL_HUGE_FREE_CALL: &str = "huge.free.call";
