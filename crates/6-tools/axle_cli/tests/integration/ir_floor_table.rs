//! Per-benchmark IR floor: the bounds traps and instruction count each shipped
//! benchmark may carry at O1 and O2.
//!
//! A row is the figure the compiler emits for that benchmark, the runtime's
//! native leaves kept as calls so it is the same on every build host, and the
//! test fails on a drift in either direction. A figure only ratchets down: lower a
//! row in the same change that earned the improvement; a row that needs raising
//! is a regression to explain, never a number to adjust. Every benchmark under
//! `tests/bench` has exactly one row, kept in name order.
//!
//! Two rows record a cost, not a target: `dijkstra_heap` and `sort_int` reads
//! through `ArrayList.get` keep their bounds guard since `size()` answers `i64`.
//! The container ceiling the relational domain reads through that accessor
//! widened with the return type, so the reads a `??` opens into stay
//! undischarged. Their rows follow what the compiler emits, and ratchet down
//! again when the proof returns.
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
//! `crew_fanout`, `idle_tasks`, `spawn_burst` and `wake_hops` read their task count
//! from the command line, and record the cold function that reads an argument too
//! long for the first buffer. The path they take holds a call to it, no more.
//!
//! `astar_grid`, `bicubic_sample`, `display_compose`, `gap_dda`, `ggx_brdf`,
//! `particles_grid`, `probe_trilinear`, `shaft_march`, `tonemap_srgb` and
//! `voxel_dda` record a cost of the arena: their scalar buffers are declared
//! outside any loop, so each is an inline bump with its zero-fill and a rewind
//! at the exit, plus the arena's save and restore helpers, where a libc
//! allocation was one call. Moved into a loop that rewinds per iteration, the
//! same buffers stay bumps, under a mark and a rewind per turn; moved into one
//! that cannot rewind, they take the allocator again.
//!
//! `astar_grid` keeps the check on its heap's child index `l = 2 * i + 1`: the
//! product is an `i32`, which wraps negative once `i` passes `2^30`, so the
//! relational product refuses to relate `l` to the array's length and nothing
//! proves `l` non-negative.
//!
//! `astar_grid`, `bicubic_sample`, `display_compose`, `fan_out_scaling`,
//! `hashmap_string`, `hashmap_string_owned`, `shaft_march`, `sparse_fill` and
//! `wake_hops` record a cost of reading an array's length without
//! `!invariant.load`: the claim let LLVM answer a header load with the
//! allocator's zero, so the length is an ordinary load, ordered against every
//! store and call that may write it. A guard keeps its trap wherever the header
//! store cannot be forwarded to the load: across a loop of element
//! stores at O2, across a call or a `memcpy` at O1. `bicubic_sample` at O2 also
//! clones its guards: O2 inlines `row4` into its four call sites where O1 keeps
//! it out of line, and every copy carries its texel reads' guards.
//!
//! `mat4_chain` and `spawn_burst` record the cost of the local copy a read-only
//! struct parameter now takes: a callee that only reads a struct of six scalars
//! or more receives the address of a copy the caller makes (`readonly.arg.copy`),
//! so the argument is an `alloca`, its stores and the callee's loads where it was
//! an aggregate value. Neither bench had the `insertvalue` / `extractvalue`
//! cascade the address removes, so at O1 and O2 the module only carries the copy;
//! at O3 the copy is gone and the run time does not move.
//!
//! `idle_tasks` keeps the guard on `parked[i]` in the loop that awaits each
//! handle: the relation between `i` and the array's length, which proves the
//! filling loop, is dropped at the `await`, although the array is a local no
//! other task can rebind. Without the wait the same read is proven. The task
//! it spawns runs the machine clone of `nap`, so the module carries the clone's
//! resume and frame beside the natural body, and the launch hands the frame to
//! the runtime with no thunk.
//!
//! `fan_out_scaling` and `idle_tasks` record the walk that gives up the tasks left in
//! an array, once for each way out of the function. Every task is awaited on the way
//! that returns, so the walk finds nothing there; on the way of a raise, the tasks
//! behind the one that raised are still in the array.
//!
//! `crew_fanout` and `wake_hops` start one worker function both ways, as a
//! thread and as a task. The task's form is a machine, which waits for its
//! permit without a stack, so the module holds the function twice and each body
//! keeps its own guards.
//!
//! `arena_micro` records the cost of one tier per slot: `prev` is reassigned
//! from a loop it outlives, so the value it is declared with stays off the
//! stack as well, and that first `Node` is an arena bump with its fast and slow
//! paths where it was a frame slot.
//!
//! `euler20_factorial_digit_sum`, the `hashmap_*` family, `lru_cache`,
//! `lzw_compress`, `nbody_f64`, `nucleotides`, `sliding_window_distinct`,
//! `strmap_intensive`, `word_freq_topk` and `simd_sort` record the cost of a
//! counted `while` the vectoriser now rewrites: a vector loop and its scalar
//! remainder stand where one loop stood. That is code, not a lost proof, and the
//! run time of the three benchmarks held against the previous compiler does not
//! move.
//!
//! The same collections grow once the probe has found the key absent, and an
//! insertion that grew probes the new table for its slot: every bench that fills
//! one carries that second probe, on the path of a growth alone. The growth is a
//! method, which the inliner leaves out of the loops of `rabin_karp_multi` and
//! `word_freq_topk`: the loops are shorter, and the module holds one more function.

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
    /// Read by the O2 floor test, which runs on a Windows host only.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub o2: Level,
}

/// One row per line so a diff shows exactly which figure moved.
#[rustfmt::skip]
pub(super) const BUDGETS: &[Budget] = &[
    Budget { bench: "append", o1: Level { traps: 1, instructions: 102 }, o2: Level { traps: 1, instructions: 98 } },
    Budget { bench: "arena_micro", o1: Level { traps: 0, instructions: 137 }, o2: Level { traps: 0, instructions: 135 } },
    Budget { bench: "arraylist_intensive", o1: Level { traps: 1, instructions: 191 }, o2: Level { traps: 1, instructions: 150 } },
    Budget { bench: "astar_grid", o1: Level { traps: 10, instructions: 762 }, o2: Level { traps: 6, instructions: 717 } },
    Budget { bench: "bicubic_sample", o1: Level { traps: 8, instructions: 420 }, o2: Level { traps: 0, instructions: 386 } },
    Budget { bench: "bits_intensive", o1: Level { traps: 0, instructions: 31 }, o2: Level { traps: 0, instructions: 24 } },
    Budget { bench: "churn", o1: Level { traps: 1, instructions: 119 }, o2: Level { traps: 1, instructions: 117 } },
    Budget { bench: "crew_fanout", o1: Level { traps: 4, instructions: 1536 }, o2: Level { traps: 4, instructions: 1758 } },
    Budget { bench: "dijkstra_heap", o1: Level { traps: 7, instructions: 467 }, o2: Level { traps: 5, instructions: 482 } },
    Budget { bench: "display_compose", o1: Level { traps: 33, instructions: 1048 }, o2: Level { traps: 14, instructions: 1048 } },
    Budget { bench: "euler10_sum_primes_sieve", o1: Level { traps: 2, instructions: 52 }, o2: Level { traps: 1, instructions: 84 } },
    Budget { bench: "euler12_divisor_counts", o1: Level { traps: 0, instructions: 36 }, o2: Level { traps: 0, instructions: 39 } },
    Budget { bench: "euler14_longest_collatz", o1: Level { traps: 0, instructions: 27 }, o2: Level { traps: 0, instructions: 28 } },
    Budget { bench: "euler1_multiples_sum", o1: Level { traps: 0, instructions: 19 }, o2: Level { traps: 0, instructions: 33 } },
    Budget { bench: "euler20_factorial_digit_sum", o1: Level { traps: 3, instructions: 138 }, o2: Level { traps: 2, instructions: 317 } },
    Budget { bench: "euler21_amicable_sum", o1: Level { traps: 0, instructions: 67 }, o2: Level { traps: 0, instructions: 57 } },
    Budget { bench: "euler23_non_abundant_sums", o1: Level { traps: 2, instructions: 97 }, o2: Level { traps: 2, instructions: 157 } },
    Budget { bench: "euler26_reciprocal_cycles", o1: Level { traps: 0, instructions: 41 }, o2: Level { traps: 0, instructions: 42 } },
    Budget { bench: "euler27_quadratic_primes", o1: Level { traps: 0, instructions: 55 }, o2: Level { traps: 0, instructions: 52 } },
    Budget { bench: "euler31_coin_ways_dp", o1: Level { traps: 1, instructions: 59 }, o2: Level { traps: 1, instructions: 46 } },
    Budget { bench: "euler34_digit_factorials", o1: Level { traps: 0, instructions: 34 }, o2: Level { traps: 0, instructions: 74 } },
    Budget { bench: "euler3_largest_prime_factor", o1: Level { traps: 0, instructions: 36 }, o2: Level { traps: 0, instructions: 48 } },
    Budget { bench: "euler4_palindrome_products", o1: Level { traps: 0, instructions: 41 }, o2: Level { traps: 0, instructions: 40 } },
    Budget { bench: "euler7_nth_prime", o1: Level { traps: 0, instructions: 37 }, o2: Level { traps: 0, instructions: 36 } },
    Budget { bench: "euler9_pythagorean_triplets", o1: Level { traps: 0, instructions: 52 }, o2: Level { traps: 0, instructions: 54 } },
    Budget { bench: "exception_chain", o1: Level { traps: 0, instructions: 66 }, o2: Level { traps: 0, instructions: 63 } },
    Budget { bench: "fan_out_scaling", o1: Level { traps: 1, instructions: 304 }, o2: Level { traps: 1, instructions: 316 } },
    Budget { bench: "fbm_noise", o1: Level { traps: 0, instructions: 163 }, o2: Level { traps: 0, instructions: 152 } },
    Budget { bench: "gap_dda", o1: Level { traps: 11, instructions: 1145 }, o2: Level { traps: 3, instructions: 1163 } },
    Budget { bench: "gather_sweep", o1: Level { traps: 1, instructions: 78 }, o2: Level { traps: 0, instructions: 97 } },
    Budget { bench: "ggx_brdf", o1: Level { traps: 0, instructions: 362 }, o2: Level { traps: 0, instructions: 358 } },
    Budget { bench: "graph_bfs_hashset", o1: Level { traps: 5, instructions: 644 }, o2: Level { traps: 5, instructions: 607 } },
    Budget { bench: "hashmap_int", o1: Level { traps: 0, instructions: 483 }, o2: Level { traps: 0, instructions: 403 } },
    Budget { bench: "hashmap_mixed", o1: Level { traps: 0, instructions: 650 }, o2: Level { traps: 0, instructions: 615 } },
    Budget { bench: "hashmap_string", o1: Level { traps: 2, instructions: 814 }, o2: Level { traps: 0, instructions: 721 } },
    Budget { bench: "hashmap_string_owned", o1: Level { traps: 1, instructions: 799 }, o2: Level { traps: 1, instructions: 712 } },
    Budget { bench: "hashset_intensive", o1: Level { traps: 0, instructions: 566 }, o2: Level { traps: 0, instructions: 492 } },
    Budget { bench: "hit_record", o1: Level { traps: 0, instructions: 455 }, o2: Level { traps: 0, instructions: 356 } },
    Budget { bench: "idle_tasks", o1: Level { traps: 1, instructions: 323 }, o2: Level { traps: 1, instructions: 303 } },
    Budget { bench: "int_format", o1: Level { traps: 5, instructions: 182 }, o2: Level { traps: 5, instructions: 179 } },
    Budget { bench: "licm_hoist", o1: Level { traps: 0, instructions: 18 }, o2: Level { traps: 0, instructions: 49 } },
    Budget { bench: "lru_cache", o1: Level { traps: 7, instructions: 682 }, o2: Level { traps: 6, instructions: 597 } },
    Budget { bench: "lzw_compress", o1: Level { traps: 0, instructions: 539 }, o2: Level { traps: 0, instructions: 442 } },
    Budget { bench: "mandelbrot", o1: Level { traps: 1, instructions: 234 }, o2: Level { traps: 1, instructions: 259 } },
    Budget { bench: "mat4_chain", o1: Level { traps: 0, instructions: 735 }, o2: Level { traps: 0, instructions: 609 } },
    Budget { bench: "math_intensive", o1: Level { traps: 0, instructions: 118 }, o2: Level { traps: 0, instructions: 110 } },
    Budget { bench: "nbody_f64", o1: Level { traps: 0, instructions: 392 }, o2: Level { traps: 0, instructions: 435 } },
    Budget { bench: "nucleotides", o1: Level { traps: 0, instructions: 401 }, o2: Level { traps: 0, instructions: 950 } },
    Budget { bench: "particles_grid", o1: Level { traps: 4, instructions: 746 }, o2: Level { traps: 3, instructions: 1298 } },
    Budget { bench: "pcg_montecarlo", o1: Level { traps: 0, instructions: 167 }, o2: Level { traps: 0, instructions: 142 } },
    Budget { bench: "probe_trilinear", o1: Level { traps: 8, instructions: 321 }, o2: Level { traps: 8, instructions: 296 } },
    Budget { bench: "quat_slerp", o1: Level { traps: 0, instructions: 472 }, o2: Level { traps: 0, instructions: 457 } },
    Budget { bench: "rabin_karp_multi", o1: Level { traps: 0, instructions: 616 }, o2: Level { traps: 0, instructions: 549 } },
    Budget { bench: "set_jaccard", o1: Level { traps: 0, instructions: 639 }, o2: Level { traps: 0, instructions: 524 } },
    Budget { bench: "sh9_irradiance", o1: Level { traps: 0, instructions: 398 }, o2: Level { traps: 0, instructions: 501 } },
    Budget { bench: "shaft_march", o1: Level { traps: 8, instructions: 553 }, o2: Level { traps: 4, instructions: 593 } },
    Budget { bench: "shared_rc_micro", o1: Level { traps: 0, instructions: 71 }, o2: Level { traps: 0, instructions: 73 } },
    Budget { bench: "simd_sort", o1: Level { traps: 3, instructions: 155 }, o2: Level { traps: 3, instructions: 195 } },
    Budget { bench: "sliding_window_distinct", o1: Level { traps: 3, instructions: 721 }, o2: Level { traps: 2, instructions: 599 } },
    Budget { bench: "sort_int", o1: Level { traps: 2, instructions: 328 }, o2: Level { traps: 1, instructions: 363 } },
    Budget { bench: "sparse_fill", o1: Level { traps: 31, instructions: 769 }, o2: Level { traps: 31, instructions: 737 } },
    Budget { bench: "spawn_await_throughput", o1: Level { traps: 0, instructions: 33 }, o2: Level { traps: 0, instructions: 30 } },
    Budget { bench: "spawn_burst", o1: Level { traps: 2, instructions: 1001 }, o2: Level { traps: 1, instructions: 1063 } },
    Budget { bench: "strmap_intensive", o1: Level { traps: 5, instructions: 821 }, o2: Level { traps: 5, instructions: 737 } },
    Budget { bench: "tonemap_srgb", o1: Level { traps: 0, instructions: 233 }, o2: Level { traps: 0, instructions: 281 } },
    Budget { bench: "trig_poly", o1: Level { traps: 0, instructions: 249 }, o2: Level { traps: 0, instructions: 227 } },
    Budget { bench: "voxel_dda", o1: Level { traps: 1, instructions: 373 }, o2: Level { traps: 1, instructions: 764 } },
    Budget { bench: "wake_hops", o1: Level { traps: 7, instructions: 991 }, o2: Level { traps: 3, instructions: 914 } },
    Budget { bench: "word_freq_topk", o1: Level { traps: 5, instructions: 983 }, o2: Level { traps: 4, instructions: 877 } },
];
