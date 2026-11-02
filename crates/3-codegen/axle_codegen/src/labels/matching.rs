//! Labels of the value-dispatch constructs: `match`, trait dispatch and the safe-field access.

// ── Match ────────────────────────────────────────────────────────────────────
pub const LL_MATCH_MERGE: &str = "match.merge";
pub const LL_MATCH_SLOT: &str = "match.slot";
pub const LL_MATCH_EQ: &str = "match.eq";
// Distinct names for the boolean folds / coercion a match pattern emits,
// so an `--emit=llvm` dump reads a conjunction / null-test / width-cast for
// what it is instead of a misleading `match.eq`.
pub const LL_MATCH_AND: &str = "match.and";
/// The block a matching or-pattern branch jumps to.
pub const LL_MATCH_OR_HIT: &str = "match.or.hit";
/// The block reached when every or-pattern branch failed.
pub const LL_MATCH_OR_MISS: &str = "match.or.miss";
/// The join of the hit and miss paths, where the folded predicate is read.
pub const LL_MATCH_OR_JOIN: &str = "match.or.join";
/// The φ carrying the folded or-pattern predicate out of the join.
pub const LL_MATCH_OR_PHI: &str = "match.or.result";
pub const LL_MATCH_IS_NULL: &str = "match.is_null";
pub const LL_MATCH_COERCE: &str = "match.coerce";
pub const LL_MATCH_VAL: &str = "match.val";
pub const LL_MATCH_BIND: &str = "match.bind";
pub const LL_MATCH_NONEXHAUSTIVE_ABORT: &str = "match.nonexhaustive.abort";

// ── Trait dispatch (RTTI switch on the receiver's `__type_id`) ───────────
pub const LL_TRAIT_TAG_LOAD: &str = "trait.tag";
pub const LL_TRAIT_DISPATCH_SLOT: &str = "trait.slot";
pub const LL_TRAIT_DISPATCH_MERGE: &str = "trait.merge";
pub const LL_TRAIT_DISPATCH_DEFAULT: &str = "trait.default";
pub const LL_TRAIT_DISPATCH_VAL: &str = "trait.val";
/// Call-site label for the `axle_panic_msg` abort emitted on the
/// switch's default arm (a receiver tag outside the implementor set —
/// `trait_dispatch_rows` drift).
pub const LL_TRAIT_DISPATCH_ABORT: &str = "trait.dispatch.abort";

/// Base name for a trait-dispatch case block. `TagSwitch` appends the arm's
/// index, so the blocks read `trait.case.0`, `trait.case.1`, … in the order
/// the implementor rows were opened.
pub const LL_TRAIT_CASE: &str = "trait.case";

// ── Trait teardown (RTTI switch on an owned `dyn Trait` value) ────────────
pub const LL_TRAIT_DROP_TAG_LOAD: &str = "trait.drop.tag";
pub const LL_TRAIT_DROP_CASE: &str = "trait.drop.case";
pub const LL_TRAIT_DROP_MERGE: &str = "trait.drop.merge";
pub const LL_TRAIT_DROP_DEFAULT: &str = "trait.drop.default";
/// The `axle_panic_msg` abort on a tag outside the implementer closure —
/// the sema/codegen drift `trait_impl_closure` rules out.
pub const LL_TRAIT_DROP_ABORT: &str = "trait.drop.abort";
pub const LL_TRAIT_DROP_IS_NULL: &str = "trait.drop.is_null";
/// Call-site label for the shared per-trait release function.
pub const LL_TRAIT_DROP_CALL: &str = "trait.drop.call";
pub const LL_TRAIT_DROP_DO_BB: &str = "trait.drop.do";
pub const LL_TRAIT_DROP_END_BB: &str = "trait.drop.end";

// ── SafeField (`?.`) ─────────────────────────────────────────────────────────
pub const LL_SAFE_SLOT: &str = "safe.slot";
pub const LL_SAFE_LOAD: &str = "safe.load";
pub const LL_SAFE_MERGE: &str = "safe.merge";
pub const LL_SAFE_ISNULL: &str = "safe.isnull";
pub const LL_SAFE_VAL: &str = "safe.val";
