//! Labels of the places a value is read from or written to: indexing, locks, fields and receivers.

// ── Index / aggregates ───────────────────────────────────────────────────────
pub const LL_INDEX_GEP: &str = "idx";
/// The address of an element whose index nothing bounds — a scalar
/// `HeapOwned<T>` or a raw `ptr<T>` addressed as a buffer.
///
/// It replaces the site's own label rather than decorating it, so the
/// un-promised address is recognisable in the IR by name. That matters twice:
/// a reader lands on the one GEP in a module that carries no `inbounds` and
/// can see at once that the omission was decided rather than dropped, and the
/// corpus gate that requires `inbounds` everywhere else has a marker to exempt
/// instead of a directory to trust.
pub const LL_UNBOUNDED_INDEX_GEP: &str = "idx.unbounded";
pub const LL_TUPLE_ALLOCA: &str = "tuple";
pub const LL_ARRAY_ALLOCA: &str = "arr";
/// The entry-block slot behind a `malloc<T>(k)` buffer sema kept in the frame:
/// the `[capacity|length]` header and the data, as one region.
pub const LL_FRAME_ARRAY_REGION: &str = "frame.arr";

// ── Synchronized ─────────────────────────────────────────────────────────────
/// The lock operand, spilled to a slot when it is not already addressable.
pub const LL_SYNC_LOCK: &str = "sync.lock";
/// The `axle_mutex_{lock,unlock}` call — on the body's entry edge and on
/// every exit edge the cleanup dispatcher walks, so one name covers both.
pub const LL_SYNC_CALL: &str = "sync.call";

// ── Field / receiver ─────────────────────────────────────────────────────────
pub const LL_RECV_TMP: &str = "recv.tmp";
pub const LL_LV_RECV_TMP: &str = "lv.recv.tmp";
pub const LL_LV_ARR_TMP: &str = "lv.arr.tmp";
pub const LL_ARR_TMP: &str = "arr.tmp";
pub const LL_FIELD_LOAD: &str = "f.load";
pub const LL_IDX_LOAD: &str = "idx.load";
/// `icmp sge %arg, lo` feeding `@llvm.assume` on a call argument whose
/// stamped `ProvenRange` bounds it below by a non-negative `lo`, so an inlined
/// accessor's `index < 0` guard folds away.
pub const LL_IDX_NONNEG: &str = "idx.nonneg";
/// `icmp sle %arg, hi` feeding a second `@llvm.assume` when the same
/// `ProvenRange` also carries a finite upper bound, so an inlined accessor's
/// upper-bounds guard folds away too.
pub const LL_IDX_UPPER_BOUND: &str = "idx.upper_bound";
pub const LL_SELF_LOAD: &str = "self.load";
