//! Cross-crate ABI / layout contract tests.
//!
//! `axle_common` is the single home for every number that two compiler crates
//! must agree on (CONV-005/006/007): a header size, a field offset, an
//! allocation-tier threshold, a runtime symbol, a packed-mark bit layout. A
//! `const _: () = assert!(...)` in `limits.rs` already fails the build when a
//! *relationship* between two of them breaks — but only for the relationships
//! spelled there. This module is the runtime-checked companion: it locks the
//! **relationships**, not just the spot values, so a well-meaning edit that
//! keeps each constant individually plausible (e.g. shrinking the shared header
//! to 8 while leaving the offsets at −16/−12/−8) is caught here rather than as
//! a silent heap-corruption in a produced binary.
//!
//! Everything here is `#[cfg(test)]` and touches only `axle_common`'s own
//! surface (no LLVM, no runtime), so `cargo test -p axle_common` runs it in
//! milliseconds.
//!
//! `clippy::assertions_on_constants` is allowed module-wide: asserting on the
//! centralized constants *is* the point here. Clippy's suggestion (hoist the
//! check into a `const _: () = assert!(...)`) is already taken in `limits.rs`
//! for the relationships expressible there; this module is the runtime-checked
//! defense-in-depth layer that additionally covers what a const-assert cannot
//! reach — the `RUNTIME_FUNCTIONS` table walk, the `String`-returning symbol
//! builders, and `HashSet` uniqueness scans.
#![allow(clippy::assertions_on_constants)]

use crate::abi::{fn_name, symbol};
use crate::{abi, limits};

/// A `u64` is a power of two iff it has exactly one set bit (0 is not one).
fn is_pow2_u64(n: u64) -> bool {
    n != 0 && n.count_ones() == 1
}

/// A `u32` power-of-two helper for the SIMD lane-width / factor constants.
fn is_pow2_u32(n: u32) -> bool {
    n != 0 && n.count_ones() == 1
}

// ─────────────────────────────────────────────────────────────────────────
// Shared<T> refcount header layout
// ─────────────────────────────────────────────────────────────────────────
mod shared_header {
    use super::*;

    #[test]
    fn test_shared_header_size_is_sixteen_and_matches_alignment() {
        assert_eq!(limits::SHARED_HEADER_SIZE, 16);
        assert_eq!(limits::SHARED_ALLOC_ALIGN, limits::SHARED_HEADER_SIZE);
    }

    /// The header and the payload alignment must both be 16 so the returned
    /// user pointer keeps the alignment an `i8x16` / `f32x4` SIMD load relies
    /// on. A header that is not a multiple of the alignment would misalign the
    /// payload that follows it.
    #[test]
    fn test_shared_header_covers_simd_payload_alignment() {
        assert!(
            limits::SHARED_ALLOC_ALIGN >= 16,
            "i8x16 needs 16-byte align"
        );
        assert!(is_pow2_u64(limits::SHARED_ALLOC_ALIGN as u64));
        assert_eq!(limits::SHARED_HEADER_SIZE % limits::SHARED_ALLOC_ALIGN, 0);
    }

    #[test]
    fn test_shared_strong_offset_is_minus_header_size() {
        assert_eq!(
            limits::SHARED_STRONG_OFFSET,
            -(limits::SHARED_HEADER_SIZE as i64)
        );
    }

    /// strong@0, weak@+4, size@+8 inside the 16-byte header: the three fields
    /// tile it exactly with no gap and no overlap.
    #[test]
    fn test_shared_fields_tile_the_header_exactly() {
        assert_eq!(limits::SHARED_WEAK_OFFSET - limits::SHARED_STRONG_OFFSET, 4);
        assert_eq!(limits::SHARED_SIZE_OFFSET - limits::SHARED_STRONG_OFFSET, 8);
        // strong(4) + weak(4) + size(8) == 16 == HEADER_SIZE. The size field
        // (8 bytes) ends exactly at the user pointer (offset 0).
        assert_eq!(limits::SHARED_SIZE_OFFSET + 8, 0);
        assert_eq!(
            (limits::SHARED_SIZE_OFFSET + 8) - limits::SHARED_STRONG_OFFSET,
            limits::SHARED_HEADER_SIZE as i64
        );
    }

    /// Every shared-header offset is negative (the header sits *before* the
    /// payload) and within the header window `[-HEADER_SIZE, 0)`.
    #[test]
    fn test_shared_offsets_are_negative_and_within_header() {
        let lo = -(limits::SHARED_HEADER_SIZE as i64);
        for off in [
            limits::SHARED_STRONG_OFFSET,
            limits::SHARED_WEAK_OFFSET,
            limits::SHARED_SIZE_OFFSET,
        ] {
            assert!(
                off < 0,
                "offset {off} must be negative (header precedes payload)"
            );
            assert!(off >= lo, "offset {off} must be within the header");
        }
    }

    /// The offsets are strictly ordered strong < weak < size — a reorder would
    /// address the wrong counter.
    #[test]
    fn test_shared_offsets_are_strictly_ordered() {
        assert!(limits::SHARED_STRONG_OFFSET < limits::SHARED_WEAK_OFFSET);
        assert!(limits::SHARED_WEAK_OFFSET < limits::SHARED_SIZE_OFFSET);
    }
}

// ─────────────────────────────────────────────────────────────────────────
// Shared header == array header (one 16-byte, 16-aligned shape)
// ─────────────────────────────────────────────────────────────────────────
mod header_parity {
    use super::*;

    #[test]
    fn test_shared_and_array_headers_are_the_same_size() {
        assert_eq!(
            limits::SHARED_HEADER_SIZE as u64,
            limits::ARRAY_HEADER_SIZE,
            "a payload must keep SIMD-load alignment under either allocator"
        );
    }

    #[test]
    fn test_both_headers_are_sixteen_byte_aligned() {
        assert_eq!(limits::ARRAY_HEADER_SIZE % 16, 0);
        assert_eq!(limits::SHARED_HEADER_SIZE % 16, 0);
    }
}

// ─────────────────────────────────────────────────────────────────────────
// Dynamic-array header layout
// ─────────────────────────────────────────────────────────────────────────
mod array_header {
    use super::*;

    /// Layout is `[ cap @ -16 | len @ -8 ][ data @ 0 ]`.
    #[test]
    fn test_array_offsets_have_the_documented_values() {
        assert_eq!(limits::ARRAY_LEN_OFFSET, -8);
        assert_eq!(limits::ARRAY_CAP_OFFSET, -16);
    }

    #[test]
    fn test_array_header_size_equals_capacity_offset_distance() {
        // The header runs from the capacity slot up to the user pointer.
        assert_eq!(
            limits::ARRAY_HEADER_SIZE,
            (-limits::ARRAY_CAP_OFFSET) as u64
        );
    }

    #[test]
    fn test_array_len_and_cap_slots_are_eight_bytes_apart() {
        assert_eq!(limits::ARRAY_LEN_OFFSET - limits::ARRAY_CAP_OFFSET, 8);
    }

    #[test]
    fn test_array_offsets_are_ordered_and_negative() {
        assert!(limits::ARRAY_CAP_OFFSET < limits::ARRAY_LEN_OFFSET);
        assert!(limits::ARRAY_LEN_OFFSET < 0);
        // The len slot (i64, 8 bytes) ends exactly at the user pointer.
        assert_eq!(limits::ARRAY_LEN_OFFSET + 8, 0);
    }

    #[test]
    fn test_array_offsets_are_within_the_header() {
        let lo = -(limits::ARRAY_HEADER_SIZE as i64);
        assert!(limits::ARRAY_CAP_OFFSET >= lo);
        assert!(limits::ARRAY_LEN_OFFSET >= lo);
    }
}

// ─────────────────────────────────────────────────────────────────────────
// String header + static-buffer tag bit
// ─────────────────────────────────────────────────────────────────────────
mod string_header {
    use super::*;

    #[test]
    fn test_string_header_holds_one_i64_length() {
        assert_eq!(limits::STRING_HEADER_SIZE, 8);
    }

    #[test]
    fn test_string_static_tag_is_the_top_bit() {
        assert_eq!(limits::STRING_STATIC_LEN_TAG, 1u64 << 63);
        assert_eq!(limits::STRING_STATIC_LEN_TAG.count_ones(), 1);
        assert_eq!(limits::STRING_STATIC_LEN_TAG.leading_zeros(), 0);
    }

    /// Real byte lengths are `< 2^63`, so the tag bit never collides with a
    /// genuine length: every non-negative `i64` length fits under the tag, and
    /// masking the tag off recovers `i64::MAX`'s worth of length space.
    #[test]
    fn test_string_static_tag_never_collides_with_a_real_length() {
        assert!(limits::STRING_STATIC_LEN_TAG > i64::MAX as u64);
        assert_eq!(limits::STRING_STATIC_LEN_TAG - 1, i64::MAX as u64);
    }
}

// ─────────────────────────────────────────────────────────────────────────
// Refcount count protocol
// ─────────────────────────────────────────────────────────────────────────
mod refcount {
    use super::*;

    /// `REFCOUNT_LAST_DROP` is the sole cross-crate refcount value (runtime
    /// last-drop return ↔ codegen last-drop predicate); it is the pre-decrement
    /// count of the single remaining owner, i.e. `1`. The *initial* counts are
    /// runtime-local (codegen never reads them) and so are asserted in the
    /// runtime, not here.
    #[test]
    fn test_last_drop_sentinel_is_the_single_owner_count() {
        assert_eq!(limits::REFCOUNT_LAST_DROP, 1);
    }

    /// The overflow guard both crates spell as `u32::MAX` bounds the counts:
    /// the last-drop sentinel sits far below it, so the guard fires only on a
    /// genuine wrap, never on a legitimate count.
    #[test]
    fn test_last_drop_sentinel_sits_below_the_overflow_guard() {
        assert!(limits::REFCOUNT_LAST_DROP < u32::MAX);
    }
}

// ─────────────────────────────────────────────────────────────────────────
// Allocation tiers
// ─────────────────────────────────────────────────────────────────────────
mod alloc_tiers {
    use super::*;

    /// stack-array budget ⊆ stack-alloc max ⊆ huge-page floor.
    #[test]
    fn test_allocation_tiers_are_strictly_ordered() {
        assert!(limits::STACK_ARRAY_BYTES_THRESHOLD <= limits::STACK_ALLOC_BYTES_MAX);
        assert!(limits::STACK_ALLOC_BYTES_MAX < limits::HUGE_PAGE_MIN_BYTES);
    }

    #[test]
    fn test_all_tier_bounds_are_non_zero() {
        assert!(limits::STACK_ARRAY_BYTES_THRESHOLD > 0);
        assert!(limits::STACK_ALLOC_BYTES_MAX > 0);
        assert!(limits::HUGE_PAGE_MIN_BYTES > 0);
        assert!(limits::STACK_ARRAY_MAX_COUNT > 0);
        assert!(limits::MEMCPY_INLINE_MAX_BYTES > 0);
    }

    /// The huge-page floor must sit on the 2 MiB transparent-huge-page
    /// boundary or `MADV_HUGEPAGE` cannot promote the region.
    #[test]
    fn test_huge_page_floor_is_the_two_mib_boundary() {
        assert_eq!(limits::HUGE_PAGE_MIN_BYTES, 2 * 1024 * 1024);
        assert!(is_pow2_u64(limits::HUGE_PAGE_MIN_BYTES));
    }

    #[test]
    fn test_byte_budgets_are_powers_of_two() {
        assert!(is_pow2_u64(limits::STACK_ALLOC_BYTES_MAX));
        assert!(is_pow2_u64(limits::STACK_ARRAY_BYTES_THRESHOLD));
        assert!(is_pow2_u64(limits::MEMCPY_INLINE_MAX_BYTES));
    }

    /// An inline memcpy below the threshold must stay within the stack-alloc
    /// tier — the two gates cannot invert.
    #[test]
    fn test_memcpy_inline_bound_fits_the_stack_tier() {
        assert!(limits::MEMCPY_INLINE_MAX_BYTES <= limits::STACK_ALLOC_BYTES_MAX);
    }
}

// ─────────────────────────────────────────────────────────────────────────
// Depth / inline thresholds
// ─────────────────────────────────────────────────────────────────────────
mod depth_and_inline {
    use super::*;

    #[test]
    fn test_depth_caps_are_non_zero() {
        assert!(limits::MAX_INHERITANCE_DEPTH > 0);
        assert!(limits::MAX_INSTANTIATE_DEPTH > 0);
        assert!(limits::MAX_PARSE_DEPTH > 0);
        assert!(limits::MAX_STATEMENT_DEPTH > 0);
        assert!(limits::MAX_EXPRESSION_CHAIN > 0);
    }

    /// The parse-depth cap must sit well below where recursive descent
    /// overflows the smallest shipped stack — a small, bounded value.
    #[test]
    fn test_parse_depth_is_conservatively_small() {
        assert!(
            limits::MAX_PARSE_DEPTH <= 64,
            "parse depth must stay well under stack limits"
        );
    }

    /// The three tree-depth caps are the same promise made for three shapes of
    /// tree, and each must stay far below the smallest shipped stack. A chain is
    /// allowed to be longer than a nest because a link costs a reader less stack
    /// than a level does, never the reverse.
    #[test]
    fn test_tree_depth_caps_rank_by_what_a_level_costs() {
        assert!(limits::MAX_STATEMENT_DEPTH <= 64);
        assert!(limits::MAX_EXPRESSION_CHAIN <= 512);
        assert!(
            limits::MAX_STATEMENT_DEPTH <= limits::MAX_EXPRESSION_CHAIN,
            "a statement level costs more stack than a chain link"
        );
    }

    /// The two inline budgets rank one scale, and their order is the coherence of
    /// the tiers: `Hint` is the **wider**, because "worth suggesting to LLVM"
    /// contains "small enough to force inline".
    ///
    /// The reverse order held while `Hint` counted top-level statements and
    /// `Always` counted them recursively — the softer tier was then the stricter
    /// one, reachable only by a body whose nesting hid its size.
    #[test]
    fn test_inline_budgets_rank_one_scale() {
        assert!(limits::INLINE_ALWAYS_STMT_THRESHOLD > 0);
        assert!(
            limits::INLINE_ALWAYS_STMT_THRESHOLD <= limits::INLINE_HINT_STMT_THRESHOLD,
            "a body small enough to force inline is small enough to suggest"
        );
    }

    /// The variadic string-concat gate is 3: at 2 parts the binary call is
    /// strictly cheaper (no parts array), so 3 is the minimum where the
    /// variadic path wins.
    #[test]
    fn test_string_concat_variadic_gate_is_three() {
        assert_eq!(limits::STRING_CONCAT_VARIADIC_MIN_PARTS, 3);
        assert!(limits::STRING_CONCAT_VARIADIC_MIN_PARTS >= 3);
    }
}

// ─────────────────────────────────────────────────────────────────────────
// SIMD widths + dispatch shapes
// ─────────────────────────────────────────────────────────────────────────
mod simd {
    use super::*;

    #[test]
    fn test_baseline_lane_width_is_128_and_a_power_of_two() {
        assert_eq!(limits::SIMD_BASELINE_LANE_BITS, 128);
        assert!(is_pow2_u32(limits::SIMD_BASELINE_LANE_BITS));
        assert!(limits::SIMD_BASELINE_LANE_BITS >= 64);
    }

    #[test]
    fn test_wider_lane_widths_are_ordered_powers_of_two() {
        assert_eq!(limits::SIMD_AVX2_LANE_BITS, 256);
        assert_eq!(limits::SIMD_AVX512_LANE_BITS, 512);
        assert!(is_pow2_u32(limits::SIMD_AVX2_LANE_BITS));
        assert!(is_pow2_u32(limits::SIMD_AVX512_LANE_BITS));
        assert!(limits::SIMD_BASELINE_LANE_BITS < limits::SIMD_AVX2_LANE_BITS);
        assert!(limits::SIMD_AVX2_LANE_BITS < limits::SIMD_AVX512_LANE_BITS);
    }

    /// Every supported element width (8/16/32/64) must divide the baseline
    /// lane width evenly, or `auto_vectorize` would compute a fractional lane
    /// count.
    #[test]
    fn test_baseline_width_divides_every_element_width() {
        for elem_bits in [8u32, 16, 32, 64] {
            assert_eq!(
                limits::SIMD_BASELINE_LANE_BITS % elem_bits,
                0,
                "baseline width must split into whole lanes for {elem_bits}-bit elems"
            );
        }
    }

    #[test]
    fn test_vectorize_factors_are_non_zero() {
        assert!(limits::AUTOVEC_MIN_TRIP_COUNT > 0);
        assert!(limits::RANDOM_ACCESS_UNROLL_FACTOR > 0);
        assert!(limits::AUTOVEC_INTERLEAVE_FACTOR > 0);
        assert!(limits::SMALL_TRIP_MAX > 0);
    }

    #[test]
    fn test_unroll_and_interleave_factors_are_powers_of_two() {
        assert!(is_pow2_u32(limits::RANDOM_ACCESS_UNROLL_FACTOR));
        assert!(is_pow2_u32(limits::AUTOVEC_INTERLEAVE_FACTOR));
    }

    #[test]
    fn test_dispatch_shapes_are_non_empty_and_well_formed() {
        assert!(!limits::SIMD_DISPATCH_SHAPES.is_empty());
        for (elem, lanes) in limits::SIMD_DISPATCH_SHAPES {
            assert!(!elem.is_empty(), "elem tag must be non-empty");
            assert!(
                is_pow2_u32(*lanes),
                "lane count {lanes} must be a power of two"
            );
            assert!(
                *elem == "f32" || *elem == "f64",
                "unexpected elem tag {elem}"
            );
        }
    }

    /// Each dispatch shape's total width must be a power-of-two bit width that
    /// the baseline or a wider register can hold — never a fractional or
    /// oversized vector.
    #[test]
    fn test_dispatch_shape_widths_are_representable() {
        for (elem, lanes) in limits::SIMD_DISPATCH_SHAPES {
            let elem_bits = if *elem == "f32" { 32 } else { 64 };
            let total = elem_bits * lanes;
            assert!(
                is_pow2_u32(total),
                "shape {elem}x{lanes} width {total} not a power of two"
            );
            assert!(
                total <= limits::SIMD_AVX512_LANE_BITS,
                "shape {elem}x{lanes} exceeds the widest supported register"
            );
        }
    }

    #[test]
    fn test_dispatch_shapes_have_no_duplicates() {
        let shapes = limits::SIMD_DISPATCH_SHAPES;
        for (i, a) in shapes.iter().enumerate() {
            for b in &shapes[i + 1..] {
                assert_ne!(a, b, "duplicate dispatch shape {a:?}");
            }
        }
    }
}

// ─────────────────────────────────────────────────────────────────────────
// Arena mark bit-packing (runtime ↔ codegen inline)
// ─────────────────────────────────────────────────────────────────────────
mod arena_mark {
    use super::*;

    #[test]
    fn test_field_masks_have_the_documented_widths() {
        assert_eq!(limits::ARENA_MARK_CURSOR_MASK, (1u64 << 32) - 1);
        assert_eq!(limits::ARENA_MARK_COUNT_MASK, (1u64 << 16) - 1);
        assert_eq!(limits::ARENA_MARK_CURSOR_MASK.count_ones(), 32);
        assert_eq!(limits::ARENA_MARK_COUNT_MASK.count_ones(), 16);
    }

    #[test]
    fn test_field_shifts_tile_the_u64_without_gap_or_overlap() {
        // cursor [0,32), bigs [32,48), chunks [48,64).
        assert_eq!(limits::ARENA_MARK_BIGS_SHIFT, 32);
        assert_eq!(limits::ARENA_MARK_CHUNKS_SHIFT, 48);
        assert_eq!(
            limits::ARENA_MARK_CHUNKS_SHIFT,
            limits::ARENA_MARK_BIGS_SHIFT + 16
        );
        assert_eq!(limits::ARENA_MARK_CHUNKS_SHIFT + 16, 64);
    }

    /// The three shifted field masks are mutually disjoint and together cover
    /// the whole `u64` — the property that makes packing lossless.
    #[test]
    fn test_shifted_field_masks_are_disjoint_and_total() {
        let cursor = limits::ARENA_MARK_CURSOR_MASK;
        let bigs = limits::ARENA_MARK_COUNT_MASK << limits::ARENA_MARK_BIGS_SHIFT;
        let chunks = limits::ARENA_MARK_COUNT_MASK << limits::ARENA_MARK_CHUNKS_SHIFT;
        assert_eq!(cursor & bigs, 0, "cursor/bigs fields overlap");
        assert_eq!(cursor & chunks, 0, "cursor/chunks fields overlap");
        assert_eq!(bigs & chunks, 0, "bigs/chunks fields overlap");
        assert_eq!(
            cursor | bigs | chunks,
            u64::MAX,
            "fields do not cover the u64"
        );
    }

    /// Pack a sample `(chunks, bigs, cursor)` with the centralized shifts /
    /// masks and unpack it back — the round-trip both the runtime and the
    /// codegen inline path must agree on.
    #[test]
    fn test_pack_unpack_round_trips() {
        let pack = |chunks: u64, bigs: u64, cursor: u64| -> u64 {
            (chunks << limits::ARENA_MARK_CHUNKS_SHIFT)
                | (bigs << limits::ARENA_MARK_BIGS_SHIFT)
                | (cursor & limits::ARENA_MARK_CURSOR_MASK)
        };
        for (chunks, bigs, cursor) in [
            (0u64, 0u64, 0u64),
            (1, 0, 4096),
            (7, 3, 65535),
            (0xFFFF, 0xFFFF, 0xFFFF_FFFF),
        ] {
            let m = pack(chunks, bigs, cursor);
            assert_eq!(m >> limits::ARENA_MARK_CHUNKS_SHIFT, chunks, "chunks field");
            assert_eq!(
                (m >> limits::ARENA_MARK_BIGS_SHIFT) & limits::ARENA_MARK_COUNT_MASK,
                bigs,
                "bigs field"
            );
            assert_eq!(m & limits::ARENA_MARK_CURSOR_MASK, cursor, "cursor field");
        }
    }

    /// The arena payload alignment lives in `abi::symbol` (inlined into the
    /// fast-path mask) while the shared-alloc alignment lives in `limits`; both
    /// are the same 16-byte, power-of-two alignment.
    #[test]
    fn test_arena_align_matches_shared_alloc_align() {
        assert_eq!(symbol::ARENA_ALIGN, limits::SHARED_ALLOC_ALIGN as u64);
        assert_eq!(symbol::ARENA_ALIGN, u64::from(limits::ALLOCATION_ALIGN));
        assert_eq!(symbol::ARENA_ALIGN, 16);
        assert!(is_pow2_u64(symbol::ARENA_ALIGN));
    }
}

// ─────────────────────────────────────────────────────────────────────────
// abi::RUNTIME_FUNCTIONS table
// ─────────────────────────────────────────────────────────────────────────
mod runtime_fn_table {
    use std::collections::HashSet;

    use super::*;

    /// Standard C library symbols the table legitimately spells with their
    /// C name (no Axle prefix).
    const LIBC_SYMBOLS: &[&str] = &["malloc", "calloc", "realloc", "free", "memcpy", "memset"];

    #[test]
    fn test_every_row_has_non_empty_names() {
        for def in abi::RUNTIME_FUNCTIONS {
            assert!(!def.llvm_symbol.is_empty(), "empty llvm_symbol");
            if let Some(name) = def.axle_name {
                assert!(!name.is_empty(), "a row with an Axle name has an empty one");
            }
        }
    }

    #[test]
    fn test_axle_names_are_unique() {
        let mut seen = HashSet::new();
        for name in abi::RUNTIME_FUNCTIONS.iter().filter_map(|d| d.axle_name) {
            assert!(seen.insert(name), "duplicate axle_name {name}");
        }
    }

    #[test]
    fn test_llvm_symbols_are_unique() {
        let mut seen = HashSet::new();
        for def in abi::RUNTIME_FUNCTIONS {
            assert!(
                seen.insert(def.llvm_symbol),
                "duplicate llvm_symbol {}",
                def.llvm_symbol
            );
        }
    }

    /// Every row round-trips through `resolve_symbol` — the resolver is derived
    /// from this table, so a lookup by any catalogued Axle name yields its LLVM
    /// symbol.
    #[test]
    fn test_resolve_symbol_round_trips_for_every_named_row() {
        for def in abi::RUNTIME_FUNCTIONS {
            let Some(name) = def.axle_name else {
                continue;
            };
            assert_eq!(
                abi::resolve_symbol(name),
                Some(def.llvm_symbol),
                "row {name} did not round-trip"
            );
        }
    }

    /// Every non-libc symbol carries the Axle runtime prefix (`axle_` or
    /// `__axle_`), so a linker resolves it against the runtime, not a stray C
    /// symbol.
    #[test]
    fn test_non_libc_symbols_carry_the_runtime_prefix() {
        for def in abi::RUNTIME_FUNCTIONS {
            let s = def.llvm_symbol;
            let prefixed = s.starts_with("axle_") || s.starts_with("__axle_");
            let libc = LIBC_SYMBOLS.contains(&s);
            assert!(
                prefixed || libc,
                "symbol {s} is neither runtime-prefixed nor a known libc name"
            );
        }
    }

    /// The two allocator families in the table are complete: each allocator has
    /// its matching deallocator, with the expected `I64 -> Ptr` alloc /
    /// `Ptr -> Void` free signatures.
    #[test]
    fn test_alloc_free_families_are_complete() {
        let row = |axle: &str| {
            abi::RUNTIME_FUNCTIONS
                .iter()
                .find(|d| d.axle_name == Some(axle))
        };

        // General libc-backed family.
        let malloc = row(fn_name::MALLOC).expect("malloc row present");
        let free = row(fn_name::FREE).expect("free row present");
        assert_eq!(malloc.params, &[abi::ParamTy::I64]);
        assert_eq!(malloc.ret, abi::ReturnTy::Ptr);
        assert_eq!(free.params, &[abi::ParamTy::Ptr]);
        assert_eq!(free.ret, abi::ReturnTy::Void);

        // Shared refcounted family.
        let shared_alloc = row(fn_name::SHARED_ALLOC).expect("shared_alloc row present");
        let shared_free = row(fn_name::SHARED_FREE).expect("shared_free row present");
        assert_eq!(shared_alloc.params, &[abi::ParamTy::I64]);
        assert_eq!(shared_alloc.ret, abi::ReturnTy::Ptr);
        assert_eq!(shared_free.params, &[abi::ParamTy::Ptr]);
        assert_eq!(shared_free.ret, abi::ReturnTy::Void);

        // The weak-free direct dealloc shares SHARED_FREE's `Ptr -> Void` ABI.
        let shared_dealloc = row(fn_name::SHARED_DEALLOC).expect("shared_dealloc row present");
        assert_eq!(shared_dealloc.params, shared_free.params);
        assert_eq!(shared_dealloc.ret, shared_free.ret);
    }

    /// Every `fn_name` a row references must resolve to a non-empty symbol, and
    /// each same-role pair (`fn_name::<X>` ↔ `symbol::<X>`) is what the row wires
    /// together — locked here so a renamed `fn_name` breaks a test, not a link.
    #[test]
    fn test_memory_rows_wire_fn_name_to_symbol() {
        assert_eq!(abi::resolve_symbol(fn_name::MALLOC), Some(symbol::MALLOC));
        assert_eq!(abi::resolve_symbol(fn_name::FREE), Some(symbol::FREE));
        assert_eq!(
            abi::resolve_symbol(fn_name::SHARED_ALLOC),
            Some(symbol::SHARED_ALLOC)
        );
        assert_eq!(
            abi::resolve_symbol(fn_name::SHARED_FREE),
            Some(symbol::SHARED_FREE)
        );
        assert_eq!(
            abi::resolve_symbol(fn_name::SHARED_DEALLOC),
            Some(symbol::SHARED_DEALLOC)
        );
        assert_eq!(abi::resolve_symbol(fn_name::THROW), Some(symbol::THROW));
    }

    #[test]
    fn test_resolve_symbol_rejects_unknown_and_empty_names() {
        assert_eq!(abi::resolve_symbol("definitely_not_a_runtime_fn"), None);
        assert_eq!(abi::resolve_symbol(""), None);
    }
}

// ─────────────────────────────────────────────────────────────────────────
// abi::symbol builders + SIMD trampoline names
// ─────────────────────────────────────────────────────────────────────────
mod symbol_builders {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn test_indexed_symbol_builders_are_prefixed_and_distinct() {
        assert_eq!(symbol::spawn_thunk_name(3), "__axle_spawn_thunk_3");
        assert_eq!(symbol::join_resume_name(3), "__axle_join_resume_3");
        assert_eq!(symbol::fnval_adapter_name(7), "__axle_fnval_adapter_7");
        assert_eq!(symbol::array_drop_thunk_name(5), "__axle_array_drop_5");

        assert!(symbol::spawn_thunk_name(0).starts_with(symbol::SPAWN_THUNK_PREFIX));
        assert!(symbol::join_resume_name(0).starts_with(symbol::JOIN_RESUME_PREFIX));
        assert!(symbol::fnval_adapter_name(0).starts_with(symbol::FNVAL_ADAPTER_PREFIX));
        assert!(symbol::array_drop_thunk_name(0).starts_with(symbol::ARRAY_DROP_THUNK_PREFIX));
    }

    /// Distinct indices must yield distinct symbols — a collision would emit
    /// two thunks under one name and link the wrong one.
    #[test]
    fn test_indexed_builders_are_injective() {
        let mut seen = HashSet::new();
        for i in 0..64u32 {
            assert!(
                seen.insert(symbol::spawn_thunk_name(i)),
                "spawn thunk collision at {i}"
            );
        }
    }

    /// The SIMD trampoline names must exactly match the `<elem>x<lanes>` suffix
    /// codegen builds for each dispatch shape — a drifted format string links
    /// against nothing.
    #[test]
    fn test_simd_symbols_match_the_dispatch_shapes() {
        for (elem, lanes) in limits::SIMD_DISPATCH_SHAPES {
            assert_eq!(
                symbol::simd_fma_symbol(elem, *lanes),
                format!("__axle_simd_fma_{elem}x{lanes}")
            );
            assert_eq!(
                symbol::simd_reduce_symbol("fadd", elem, *lanes),
                format!("__axle_simd_reduce_fadd_{elem}x{lanes}")
            );
        }
    }

    #[test]
    fn test_prefix_constants_start_with_the_axle_marker() {
        for p in [
            symbol::SPAWN_THUNK_PREFIX,
            symbol::JOIN_RESUME_PREFIX,
            symbol::FNVAL_ADAPTER_PREFIX,
            symbol::ARRAY_DROP_THUNK_PREFIX,
        ] {
            assert!(
                p.starts_with("__axle_"),
                "prefix {p} lacks the runtime marker"
            );
        }
    }
}

// ─────────────────────────────────────────────────────────────────────────
// abi::mod protocol sentinels + tags
// ─────────────────────────────────────────────────────────────────────────
mod protocol_sentinels {
    use super::*;

    #[test]
    fn test_no_class_id_is_the_u32_sentinel() {
        assert_eq!(abi::NO_CLASS_ID, u32::MAX);
    }

    #[test]
    fn test_exception_message_field_is_first() {
        assert_eq!(abi::EXCEPTION_MESSAGE_FIELD_INDEX, 0);
    }

    #[test]
    fn test_fastcc_and_ptr_align_have_the_documented_values() {
        assert_eq!(abi::LLVM_CALLCONV_FAST, 8);
        assert_eq!(abi::PTR_ALIGN_BYTES, 8);
        assert!(is_pow2_u32(abi::PTR_ALIGN_BYTES));
        // A pointer's ABI alignment cannot exceed the shared allocation's.
        assert!(abi::PTR_ALIGN_BYTES as usize <= limits::SHARED_ALLOC_ALIGN);
    }

    /// The coroutine word-0 protocol: `START` and `DONE` are distinct, and the
    /// suspension states (`1..=N`) never collide with either terminal state.
    #[test]
    fn test_async_state_words_are_distinct_terminals() {
        assert_eq!(abi::ASYNC_STATE_START, 0);
        assert_eq!(abi::ASYNC_STATE_DONE, -1);
        assert_ne!(abi::ASYNC_STATE_START, abi::ASYNC_STATE_DONE);
        // Suspension states are the positive integers, disjoint from both.
        assert!(abi::ASYNC_STATE_START >= 0);
        assert!(abi::ASYNC_STATE_DONE < 0);
    }

    #[test]
    fn test_async_drop_kinds_are_a_contiguous_distinct_set() {
        let kinds = [
            abi::ASYNC_DROP_NONE,
            abi::ASYNC_DROP_STRING,
            abi::ASYNC_DROP_SHARED,
            abi::ASYNC_DROP_OWNED,
            abi::ASYNC_DROP_JOIN_STATE,
            abi::ASYNC_DROP_ARRAY,
        ];
        assert_eq!(kinds, [0, 1, 2, 3, 4, 5]);
        for (i, a) in kinds.iter().enumerate() {
            for b in &kinds[i + 1..] {
                assert_ne!(a, b, "async drop kinds must be distinct");
            }
        }
    }

    /// The frame-teardown descriptor's three fields must tile its stride
    /// exactly: a gap reads padding as a value, an overlap reads one field as
    /// two. Neither side can check this at link time — the entries are plain
    /// bytes — so the arithmetic is asserted where the layout is stated.
    #[test]
    fn test_async_frame_drop_entry_fields_tile_its_stride() {
        let word = 8;
        assert_eq!(abi::ASYNC_FRAME_DROP_OFFSET, 0);
        assert_eq!(
            abi::ASYNC_FRAME_DROP_KIND,
            abi::ASYNC_FRAME_DROP_OFFSET + word
        );
        assert_eq!(
            abi::ASYNC_FRAME_DROP_DTOR,
            abi::ASYNC_FRAME_DROP_KIND + word
        );
        assert_eq!(
            abi::ASYNC_FRAME_DROP_STRIDE,
            abi::ASYNC_FRAME_DROP_DTOR + word,
            "the stride must cover every field and no more"
        );
    }

    #[test]
    fn test_join_step_outcomes_are_distinct() {
        let outcomes = [
            abi::JOIN_STEP_PENDING,
            abi::JOIN_STEP_DONE,
            abi::JOIN_STEP_THREW,
        ];
        assert_eq!(outcomes, [0, 1, 2]);
        for (i, a) in outcomes.iter().enumerate() {
            for b in &outcomes[i + 1..] {
                assert_ne!(a, b, "join-step outcomes must be distinct");
            }
        }
    }

    /// The runtime-abort message constants are non-empty — an empty diagnostic
    /// would print nothing at the abort site.
    #[test]
    fn test_abort_messages_are_non_empty() {
        for m in [
            abi::ARRAY_ALLOC_SIZE_OVERFLOW_MSG,
            abi::ARRAY_ALLOC_COUNT_NEGATIVE_MSG,
            abi::ARRAY_ALLOC_OUT_OF_MEMORY_MSG,
            abi::ARENA_ALLOC_OUT_OF_MEMORY_MSG,
            abi::SORT_KEY_NON_RADIX_MSG,
            abi::REFCOUNT_INC_OVERFLOW_MSG,
            abi::REFCOUNT_DEC_UNDERFLOW_MSG,
        ] {
            assert!(!m.is_empty(), "abort message must be non-empty");
        }
    }
}
