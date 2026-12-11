//! Labels of the builtin lowerings: print, string byte and word reads, `hash_key`,
//! `compare`, `sortKey`, the bit intrinsics, FFI string cleanup and RTTI checks.
//!
//! Names are `<builtin>.<value>` (`hash.mix.xor`, `compare.a.nan`), one prefix
//! per lowering so a dump shows which builtin produced a value.

// ── Builtins ─────────────────────────────────────────────────────────────────
/// Call-site label of the `printf` wrapper `emit_print_arg` emits; not
/// `axle_common::abi::fn_name::PRINT`, which is a HIR builtin key.
pub const LL_PRINT_CALL: &str = "print";
pub const LL_CSTR: &str = "cstr";
/// The `(name_ptr, class_id)` array `main`'s prologue hands to
/// `axle_register_exception_classes` in one call.
pub const LL_EXCEPTION_CLASS_TABLE: &str = "exception_class_table";

// ── FFI string ownership cleanup ─────────────────────────────────────────────
pub const LL_FFI_STR_PTR: &str = "ffi_str.ptr";
pub const LL_FFI_STR_FREE_CALL: &str = "ffi_str.free";

// ── RTTI ─────────────────────────────────────────────────────────────────────
pub const LL_RTTI_TAG_PTR: &str = "rtti_tag_ptr";
pub const LL_RTTI_TAG_LOAD: &str = "rtti_tag_load";
pub const LL_RTTI_IS_CHECK: &str = "rtti_is_check";

// ── Builtin lowerings: values a dump should name ─────────────────────────────
/// The byte a `__string_byte_at` reads, its address, and its widening.
pub const LL_STRING_BYTE_PTR: &str = "str.byte.ptr";
pub const LL_STRING_BYTE: &str = "str.byte";
pub const LL_STRING_BYTE_WIDE: &str = "str.byte.wide";
/// The word a `__string_word_at` / `__string_word32_at` reads, its address, and
/// the 32-bit read's widening.
pub const LL_STRING_WORD_PTR: &str = "str.word.ptr";
pub const LL_STRING_WORD: &str = "str.word";
pub const LL_STRING_WORD32: &str = "str.word32";
pub const LL_STRING_WORD32_WIDE: &str = "str.word32.wide";

/// The `hash_key` lowering: a narrow key widened, a handle read as an address,
/// the two seed words, and the SplitMix64 steps.
pub const LL_HASH_KEY_WIDE: &str = "hash.key.wide";
pub const LL_HASH_KEY_ADDR: &str = "hash.key.addr";
pub const LL_HASH_SEED_LO_LOAD: &str = "hash.seed.lo";
pub const LL_HASH_SEED_HI_LOAD: &str = "hash.seed.hi";
pub const LL_HASH_STDLIB_CALL: &str = "hash.stdlib";
pub const LL_HASH_MIX_SEEDED: &str = "hash.mix.seeded";
pub const LL_HASH_MIX_SHIFT: &str = "hash.mix.shift";
pub const LL_HASH_MIX_XOR: &str = "hash.mix.xor";
pub const LL_HASH_MIX_MUL: &str = "hash.mix.mul";
pub const LL_HASH_MIX_KEYED: &str = "hash.mix.keyed";

/// The `compare` lowering: pointer identity, the two orderings, the NaN-last
/// float order and the three-way result.
pub const LL_COMPARE_ADDR_A: &str = "compare.addr.a";
pub const LL_COMPARE_ADDR_B: &str = "compare.addr.b";
pub const LL_COMPARE_GT: &str = "compare.gt";
pub const LL_COMPARE_LT: &str = "compare.lt";
pub const LL_COMPARE_A_NAN: &str = "compare.a.nan";
pub const LL_COMPARE_B_NAN: &str = "compare.b.nan";
pub const LL_COMPARE_A_NUMBER: &str = "compare.a.number";
pub const LL_COMPARE_B_NUMBER: &str = "compare.b.number";
pub const LL_COMPARE_A_NAN_ONLY: &str = "compare.a.nan.only";
pub const LL_COMPARE_B_NAN_ONLY: &str = "compare.b.nan.only";
pub const LL_COMPARE_GT_WIDE: &str = "compare.gt.wide";
pub const LL_COMPARE_LT_WIDE: &str = "compare.lt.wide";
pub const LL_COMPARE_RESULT: &str = "compare.result";
pub const LL_COMPARE_STRING_CALL: &str = "compare.string";

/// The `sortKey` lowering.
pub const LL_SORT_KEY_SIGN_FLIPPED: &str = "sortkey.flipped";
pub const LL_SORT_KEY_BITS: &str = "sortkey.bits";
pub const LL_SORT_KEY_IS_NAN: &str = "sortkey.is_nan";
pub const LL_SORT_KEY_RESULT: &str = "sortkey.result";
pub const LL_SORT_KEY_WIDE: &str = "sortkey.wide";
pub const LL_SORT_KEY_SIGN_SPREAD: &str = "sortkey.spread";
pub const LL_SORT_KEY_MASK: &str = "sortkey.mask";
pub const LL_SORT_KEY_ORDERED: &str = "sortkey.ordered";

/// The bit-intrinsic lowerings: a rotate count brought to the value's width,
/// and the intrinsic's result.
pub const LL_BIT_COUNT_WIDE: &str = "bit.count.wide";
pub const LL_BIT_INTRINSIC: &str = "bit.intrinsic";
