//! Per-benchmark IR floor: the bounds traps and instruction count each shipped
//! benchmark may carry at O1 and O2.
//!
//! A row is the figure the compiler emits for that benchmark, and the test
//! fails on a drift in either direction. A figure only ratchets down: lower a
//! row in the same change that earned the improvement; a row that needs raising
//! is a regression to explain, never a number to adjust. Every benchmark under
//! `tests/bench` has exactly one row, kept in name order.

//! Two rows record a cost, not a target: `dijkstra_heap` and `sort_int` reads
//! through `ArrayList.get` keep their bounds guard since `size()` answers `i64`.
//! The container ceiling the relational domain reads through that accessor
//! widened with the return type, so the reads a `??` opens into stay
//! undischarged; §468 holds the finding and the repro. Their rows follow what
//! the compiler emits, and ratchet down again when the proof returns.
//!
//! `gather_sweep` at O1 also records a cost: `new i64[len]` hands back zeroed
//! slots and the loop that follows overwrites every one of them. O2 folds the
//! zero-fill into that loop; O1 keeps the `memset` call and its size arithmetic.
//!
//! `spawn_await_throughput` at O1 records a cost too: a launch that packs
//! arguments is handed the function that gives its block back when the runtime
//! refuses it, and that function is in the module whether or not a refusal ever
//! happens. With nothing owed to the arguments it frees the block and returns.
//! The row is what the compiler emits with it.
//!
/// What one optimisation level may emit for one benchmark.
pub(super) struct Level {
    /// `call void @axle_panic_oob` sites left in the module.
    pub traps: usize,
    /// Instructions inside function bodies.
    pub instructions: usize,
}

/// One benchmark's floor at both levels.
pub(super) struct Budget {
    /// File stem under `tests/bench/`.
    pub bench: &'static str,
    pub o1: Level,
    pub o2: Level,
}

/// One row per line so a diff shows exactly which figure moved.
#[rustfmt::skip]
pub(super) const BUDGETS: &[Budget] = &[
    Budget { bench: "append", o1: Level { traps: 1, instructions: 102 }, o2: Level { traps: 1, instructions: 98 } },
    Budget { bench: "arena_micro", o1: Level { traps: 0, instructions: 118 }, o2: Level { traps: 0, instructions: 120 } },
    Budget { bench: "arraylist_intensive", o1: Level { traps: 2, instructions: 199 }, o2: Level { traps: 2, instructions: 156 } },
    Budget { bench: "astar_grid", o1: Level { traps: 13, instructions: 586 }, o2: Level { traps: 10, instructions: 677 } },
    Budget { bench: "bicubic_sample", o1: Level { traps: 8, instructions: 327 }, o2: Level { traps: 0, instructions: 305 } },
    Budget { bench: "bits_intensive", o1: Level { traps: 0, instructions: 31 }, o2: Level { traps: 0, instructions: 24 } },
    Budget { bench: "churn", o1: Level { traps: 1, instructions: 116 }, o2: Level { traps: 1, instructions: 130 } },
    Budget { bench: "crew_fanout", o1: Level { traps: 2, instructions: 1199 }, o2: Level { traps: 2, instructions: 2769 } },
    Budget { bench: "dijkstra_heap", o1: Level { traps: 8, instructions: 478 }, o2: Level { traps: 6, instructions: 490 } },
    Budget { bench: "display_compose", o1: Level { traps: 34, instructions: 878 }, o2: Level { traps: 15, instructions: 765 } },
    Budget { bench: "euler10_sum_primes_sieve", o1: Level { traps: 2, instructions: 52 }, o2: Level { traps: 1, instructions: 84 } },
    Budget { bench: "euler12_divisor_counts", o1: Level { traps: 0, instructions: 36 }, o2: Level { traps: 0, instructions: 39 } },
    Budget { bench: "euler14_longest_collatz", o1: Level { traps: 0, instructions: 31 }, o2: Level { traps: 0, instructions: 28 } },
    Budget { bench: "euler1_multiples_sum", o1: Level { traps: 0, instructions: 19 }, o2: Level { traps: 0, instructions: 33 } },
    Budget { bench: "euler20_factorial_digit_sum", o1: Level { traps: 3, instructions: 86 }, o2: Level { traps: 3, instructions: 112 } },
    Budget { bench: "euler21_amicable_sum", o1: Level { traps: 0, instructions: 67 }, o2: Level { traps: 0, instructions: 57 } },
    Budget { bench: "euler23_non_abundant_sums", o1: Level { traps: 4, instructions: 105 }, o2: Level { traps: 4, instructions: 157 } },
    Budget { bench: "euler26_reciprocal_cycles", o1: Level { traps: 0, instructions: 41 }, o2: Level { traps: 0, instructions: 42 } },
    Budget { bench: "euler27_quadratic_primes", o1: Level { traps: 0, instructions: 64 }, o2: Level { traps: 0, instructions: 52 } },
    Budget { bench: "euler31_coin_ways_dp", o1: Level { traps: 1, instructions: 59 }, o2: Level { traps: 1, instructions: 46 } },
    Budget { bench: "euler34_digit_factorials", o1: Level { traps: 0, instructions: 34 }, o2: Level { traps: 0, instructions: 74 } },
    Budget { bench: "euler3_largest_prime_factor", o1: Level { traps: 0, instructions: 36 }, o2: Level { traps: 0, instructions: 48 } },
    Budget { bench: "euler4_palindrome_products", o1: Level { traps: 0, instructions: 41 }, o2: Level { traps: 0, instructions: 40 } },
    Budget { bench: "euler7_nth_prime", o1: Level { traps: 0, instructions: 46 }, o2: Level { traps: 0, instructions: 36 } },
    Budget { bench: "euler9_pythagorean_triplets", o1: Level { traps: 0, instructions: 52 }, o2: Level { traps: 0, instructions: 54 } },
    Budget { bench: "exception_chain", o1: Level { traps: 0, instructions: 66 }, o2: Level { traps: 0, instructions: 63 } },
    Budget { bench: "fan_out_scaling", o1: Level { traps: 1, instructions: 279 }, o2: Level { traps: 0, instructions: 289 } },
    Budget { bench: "fbm_noise", o1: Level { traps: 0, instructions: 161 }, o2: Level { traps: 0, instructions: 152 } },
    Budget { bench: "gap_dda", o1: Level { traps: 19, instructions: 1079 }, o2: Level { traps: 13, instructions: 1024 } },
    Budget { bench: "gather_sweep", o1: Level { traps: 1, instructions: 78 }, o2: Level { traps: 0, instructions: 95 } },
    Budget { bench: "ggx_brdf", o1: Level { traps: 9, instructions: 314 }, o2: Level { traps: 0, instructions: 279 } },
    Budget { bench: "graph_bfs_hashset", o1: Level { traps: 6, instructions: 632 }, o2: Level { traps: 7, instructions: 592 } },
    Budget { bench: "hashmap_int", o1: Level { traps: 0, instructions: 449 }, o2: Level { traps: 0, instructions: 372 } },
    Budget { bench: "hashmap_mixed", o1: Level { traps: 0, instructions: 607 }, o2: Level { traps: 0, instructions: 587 } },
    Budget { bench: "hashmap_string", o1: Level { traps: 0, instructions: 780 }, o2: Level { traps: 0, instructions: 709 } },
    Budget { bench: "hashmap_string_owned", o1: Level { traps: 0, instructions: 776 }, o2: Level { traps: 0, instructions: 701 } },
    Budget { bench: "hashset_intensive", o1: Level { traps: 0, instructions: 535 }, o2: Level { traps: 0, instructions: 465 } },
    Budget { bench: "hit_record", o1: Level { traps: 0, instructions: 455 }, o2: Level { traps: 0, instructions: 356 } },
    Budget { bench: "int_format", o1: Level { traps: 5, instructions: 180 }, o2: Level { traps: 5, instructions: 177 } },
    Budget { bench: "licm_hoist", o1: Level { traps: 0, instructions: 18 }, o2: Level { traps: 0, instructions: 49 } },
    Budget { bench: "lru_cache", o1: Level { traps: 8, instructions: 661 }, o2: Level { traps: 8, instructions: 569 } },
    Budget { bench: "lzw_compress", o1: Level { traps: 0, instructions: 511 }, o2: Level { traps: 0, instructions: 431 } },
    Budget { bench: "mandelbrot", o1: Level { traps: 1, instructions: 234 }, o2: Level { traps: 1, instructions: 259 } },
    Budget { bench: "mat4_chain", o1: Level { traps: 0, instructions: 624 }, o2: Level { traps: 0, instructions: 552 } },
    Budget { bench: "math_intensive", o1: Level { traps: 0, instructions: 118 }, o2: Level { traps: 0, instructions: 110 } },
    Budget { bench: "nbody_f64", o1: Level { traps: 0, instructions: 399 }, o2: Level { traps: 0, instructions: 338 } },
    Budget { bench: "nucleotides", o1: Level { traps: 5, instructions: 337 }, o2: Level { traps: 5, instructions: 874 } },
    Budget { bench: "particles_grid", o1: Level { traps: 9, instructions: 565 }, o2: Level { traps: 6, instructions: 1268 } },
    Budget { bench: "pcg_montecarlo", o1: Level { traps: 1, instructions: 171 }, o2: Level { traps: 0, instructions: 142 } },
    Budget { bench: "probe_trilinear", o1: Level { traps: 8, instructions: 231 }, o2: Level { traps: 8, instructions: 219 } },
    Budget { bench: "quat_slerp", o1: Level { traps: 0, instructions: 472 }, o2: Level { traps: 0, instructions: 457 } },
    Budget { bench: "rabin_karp_multi", o1: Level { traps: 0, instructions: 539 }, o2: Level { traps: 0, instructions: 515 } },
    Budget { bench: "set_jaccard", o1: Level { traps: 0, instructions: 611 }, o2: Level { traps: 0, instructions: 507 } },
    Budget { bench: "sh9_irradiance", o1: Level { traps: 9, instructions: 406 }, o2: Level { traps: 9, instructions: 709 } },
    Budget { bench: "shaft_march", o1: Level { traps: 8, instructions: 431 }, o2: Level { traps: 5, instructions: 1469 } },
    Budget { bench: "shared_rc_micro", o1: Level { traps: 0, instructions: 71 }, o2: Level { traps: 0, instructions: 82 } },
    Budget { bench: "simd_sort", o1: Level { traps: 3, instructions: 142 }, o2: Level { traps: 3, instructions: 182 } },
    Budget { bench: "sliding_window_distinct", o1: Level { traps: 4, instructions: 697 }, o2: Level { traps: 3, instructions: 576 } },
    Budget { bench: "sort_int", o1: Level { traps: 3, instructions: 329 }, o2: Level { traps: 2, instructions: 369 } },
    Budget { bench: "sparse_fill", o1: Level { traps: 27, instructions: 740 }, o2: Level { traps: 30, instructions: 726 } },
    Budget { bench: "spawn_await_throughput", o1: Level { traps: 0, instructions: 33 }, o2: Level { traps: 0, instructions: 28 } },
    Budget { bench: "spawn_burst", o1: Level { traps: 7, instructions: 703 }, o2: Level { traps: 1, instructions: 1447 } },
    Budget { bench: "strmap_intensive", o1: Level { traps: 5, instructions: 764 }, o2: Level { traps: 5, instructions: 721 } },
    Budget { bench: "tonemap_srgb", o1: Level { traps: 0, instructions: 130 }, o2: Level { traps: 0, instructions: 156 } },
    Budget { bench: "trig_poly", o1: Level { traps: 0, instructions: 249 }, o2: Level { traps: 0, instructions: 227 } },
    Budget { bench: "voxel_dda", o1: Level { traps: 1, instructions: 286 }, o2: Level { traps: 1, instructions: 682 } },
    Budget { bench: "wake_hops", o1: Level { traps: 5, instructions: 706 }, o2: Level { traps: 2, instructions: 1013 } },
    Budget { bench: "word_freq_topk", o1: Level { traps: 6, instructions: 961 }, o2: Level { traps: 5, instructions: 893 } },
];
