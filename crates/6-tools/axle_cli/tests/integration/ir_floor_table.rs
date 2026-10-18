//! Per-benchmark IR floor: the bounds traps and instruction count each shipped
//! benchmark may carry at O1 and O2.
//!
//! A row is the figure the compiler emits for that benchmark, and the test
//! fails on a drift in either direction. A figure only ratchets down: lower a
//! row in the same change that earned the improvement; a row that needs raising
//! is a regression to explain, never a number to adjust. Every benchmark under
//! `tests/bench` has exactly one row, kept in name order.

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
    Budget { bench: "append", o1: Level { traps: 2, instructions: 184 }, o2: Level { traps: 2, instructions: 183 } },
    Budget { bench: "arena_micro", o1: Level { traps: 0, instructions: 118 }, o2: Level { traps: 0, instructions: 120 } },
    Budget { bench: "arraylist_intensive", o1: Level { traps: 2, instructions: 174 }, o2: Level { traps: 2, instructions: 148 } },
    Budget { bench: "bits_intensive", o1: Level { traps: 0, instructions: 31 }, o2: Level { traps: 0, instructions: 24 } },
    Budget { bench: "churn", o1: Level { traps: 2, instructions: 198 }, o2: Level { traps: 2, instructions: 215 } },
    Budget { bench: "crew_fanout", o1: Level { traps: 4, instructions: 2310 }, o2: Level { traps: 2, instructions: 2769 } },
    Budget { bench: "dijkstra_heap", o1: Level { traps: 10, instructions: 489 }, o2: Level { traps: 6, instructions: 444 } },
    Budget { bench: "euler10_sum_primes_sieve", o1: Level { traps: 2, instructions: 52 }, o2: Level { traps: 1, instructions: 84 } },
    Budget { bench: "euler12_divisor_counts", o1: Level { traps: 0, instructions: 36 }, o2: Level { traps: 0, instructions: 39 } },
    Budget { bench: "euler14_longest_collatz", o1: Level { traps: 0, instructions: 31 }, o2: Level { traps: 0, instructions: 28 } },
    Budget { bench: "euler1_multiples_sum", o1: Level { traps: 0, instructions: 19 }, o2: Level { traps: 0, instructions: 33 } },
    Budget { bench: "euler20_factorial_digit_sum", o1: Level { traps: 3, instructions: 86 }, o2: Level { traps: 3, instructions: 112 } },
    Budget { bench: "euler21_amicable_sum", o1: Level { traps: 0, instructions: 67 }, o2: Level { traps: 0, instructions: 57 } },
    Budget { bench: "euler23_non_abundant_sums", o1: Level { traps: 4, instructions: 105 }, o2: Level { traps: 4, instructions: 157 } },
    Budget { bench: "euler26_reciprocal_cycles", o1: Level { traps: 0, instructions: 49 }, o2: Level { traps: 0, instructions: 42 } },
    Budget { bench: "euler27_quadratic_primes", o1: Level { traps: 0, instructions: 64 }, o2: Level { traps: 0, instructions: 52 } },
    Budget { bench: "euler31_coin_ways_dp", o1: Level { traps: 2, instructions: 72 }, o2: Level { traps: 1, instructions: 99 } },
    Budget { bench: "euler34_digit_factorials", o1: Level { traps: 0, instructions: 34 }, o2: Level { traps: 0, instructions: 59 } },
    Budget { bench: "euler3_largest_prime_factor", o1: Level { traps: 0, instructions: 36 }, o2: Level { traps: 0, instructions: 48 } },
    Budget { bench: "euler4_palindrome_products", o1: Level { traps: 0, instructions: 41 }, o2: Level { traps: 0, instructions: 40 } },
    Budget { bench: "euler7_nth_prime", o1: Level { traps: 0, instructions: 46 }, o2: Level { traps: 0, instructions: 36 } },
    Budget { bench: "euler9_pythagorean_triplets", o1: Level { traps: 0, instructions: 52 }, o2: Level { traps: 0, instructions: 54 } },
    Budget { bench: "exception_chain", o1: Level { traps: 0, instructions: 66 }, o2: Level { traps: 0, instructions: 63 } },
    Budget { bench: "fan_out_scaling", o1: Level { traps: 1, instructions: 279 }, o2: Level { traps: 0, instructions: 289 } },
    Budget { bench: "gather_sweep", o1: Level { traps: 1, instructions: 75 }, o2: Level { traps: 0, instructions: 95 } },
    Budget { bench: "graph_bfs_hashset", o1: Level { traps: 7, instructions: 618 }, o2: Level { traps: 7, instructions: 572 } },
    Budget { bench: "hashmap_int", o1: Level { traps: 0, instructions: 449 }, o2: Level { traps: 0, instructions: 362 } },
    Budget { bench: "hashmap_mixed", o1: Level { traps: 0, instructions: 593 }, o2: Level { traps: 0, instructions: 540 } },
    Budget { bench: "hashmap_string", o1: Level { traps: 0, instructions: 780 }, o2: Level { traps: 0, instructions: 663 } },
    Budget { bench: "hashmap_string_owned", o1: Level { traps: 0, instructions: 776 }, o2: Level { traps: 0, instructions: 655 } },
    Budget { bench: "hashset_intensive", o1: Level { traps: 0, instructions: 535 }, o2: Level { traps: 0, instructions: 447 } },
    Budget { bench: "int_format", o1: Level { traps: 6, instructions: 256 }, o2: Level { traps: 6, instructions: 259 } },
    Budget { bench: "licm_hoist", o1: Level { traps: 0, instructions: 18 }, o2: Level { traps: 0, instructions: 49 } },
    Budget { bench: "lru_cache", o1: Level { traps: 8, instructions: 661 }, o2: Level { traps: 8, instructions: 552 } },
    Budget { bench: "lzw_compress", o1: Level { traps: 1, instructions: 511 }, o2: Level { traps: 0, instructions: 406 } },
    Budget { bench: "mandelbrot", o1: Level { traps: 1, instructions: 234 }, o2: Level { traps: 1, instructions: 259 } },
    Budget { bench: "math_intensive", o1: Level { traps: 0, instructions: 118 }, o2: Level { traps: 0, instructions: 110 } },
    Budget { bench: "nucleotides", o1: Level { traps: 5, instructions: 337 }, o2: Level { traps: 5, instructions: 874 } },
    Budget { bench: "rabin_karp_multi", o1: Level { traps: 0, instructions: 539 }, o2: Level { traps: 0, instructions: 497 } },
    Budget { bench: "set_jaccard", o1: Level { traps: 0, instructions: 565 }, o2: Level { traps: 0, instructions: 489 } },
    Budget { bench: "shared_rc_micro", o1: Level { traps: 0, instructions: 71 }, o2: Level { traps: 0, instructions: 82 } },
    Budget { bench: "simd_sort", o1: Level { traps: 3, instructions: 142 }, o2: Level { traps: 3, instructions: 182 } },
    Budget { bench: "sliding_window_distinct", o1: Level { traps: 4, instructions: 697 }, o2: Level { traps: 3, instructions: 558 } },
    Budget { bench: "sort_int", o1: Level { traps: 3, instructions: 350 }, o2: Level { traps: 2, instructions: 411 } },
    Budget { bench: "spawn_await_throughput", o1: Level { traps: 0, instructions: 29 }, o2: Level { traps: 0, instructions: 28 } },
    Budget { bench: "spawn_burst", o1: Level { traps: 7, instructions: 1294 }, o2: Level { traps: 1, instructions: 1447 } },
    Budget { bench: "strmap_intensive", o1: Level { traps: 6, instructions: 930 }, o2: Level { traps: 6, instructions: 827 } },
    Budget { bench: "wake_hops", o1: Level { traps: 6, instructions: 861 }, o2: Level { traps: 2, instructions: 1013 } },
    Budget { bench: "word_freq_topk", o1: Level { traps: 6, instructions: 961 }, o2: Level { traps: 5, instructions: 863 } },
];
