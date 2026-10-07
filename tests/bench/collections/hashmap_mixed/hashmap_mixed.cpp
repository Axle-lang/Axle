// HashMap<i64, i64> mixed alloc/dealloc stress — C++ reference variant.
// Shared logic with hashmap_mixed.axle / hashmap_mixed.rs.
// See the .axle file for the workload description.
//
// Compile with:
//   clang++ -O3 -std=c++20 -march=native -o hashmap_mixed_cpp_o3 hashmap_mixed.cpp
//
// `std::hash<int64_t>` is the identity — a third hash, beside Axle's keyed
// SplitMix64 and Rust's keyed SipHash-1-3. And the table family differs:
// libstdc++'s node-based chained buckets allocate and free per entry, which is
// the teardown volume this bench hammers.

#include <cstdint>
#include <iostream>
#include <unordered_map>
#include <utility>

using Map = std::unordered_map<int64_t, int64_t>;

// Park–Miller minimal-standard LCG (matches the other hashmap benches).
static int64_t lcg(int64_t s) { return (s * 48271) % 2147483647; }

// Insert `rounds` entries into `m`, threading and returning the seed so the
// caller keeps the deterministic stream going.
static int64_t stir(Map& m, int64_t seed, int64_t rounds, int64_t keyspace) {
    int64_t s = seed;
    for (int64_t i = 0; i < rounds; ++i) {
        s = lcg(s);
        m[s % keyspace] = s % 100000;
    }
    return s;
}

// `count` single-probe lookups; returns the checksum of the hits.
static int64_t probe(const Map& m, int64_t seed, int64_t count, int64_t keyspace) {
    int64_t s = seed;
    int64_t sum = 0;
    for (int64_t i = 0; i < count; ++i) {
        s = lcg(s);
        auto it = m.find(s % keyspace);
        if (it != m.end()) {
            sum += it->second;
        }
    }
    return sum;
}

// Allocate a local map, fill it through a nested loop (outer × inner ≥ 1000
// puts), probe it ≥ 30×, then let it die at scope exit. Returns a scalar
// checksum so the map itself never escapes this frame.
static int64_t brew(int64_t seed, int64_t outer, int64_t inner, int64_t keyspace) {
    Map m;
    int64_t s = seed;
    for (int64_t a = 0; a < outer; ++a) {
        s = stir(m, s, inner, keyspace);
    }
    int64_t hits = probe(m, s, 30, keyspace);
    return hits + static_cast<int64_t>(m.size());
}

// Allocate a map, fill it with ≥ 1000 entries, and hand it back — the map
// ESCAPES this frame.
static Map forge(int64_t seed, int64_t rounds, int64_t keyspace) {
    Map m;
    stir(m, seed, rounds, keyspace);
    return m;
}

// Orchestrate `reps` brews plus periodic escaping forges, threading the LCG
// from `seed0` and accumulating a checksum + the total live-key volume.
static int64_t concoct(int64_t reps, int64_t keyspace, int64_t seed0) {
    int64_t total = 0;
    int64_t volume = 0;
    int64_t seed = seed0;
    for (int64_t r = 0; r < reps; ++r) {
        seed = lcg(seed);
        int64_t outer = 2 + (seed % 3);
        int64_t inner = 600 + (seed % 400);
        total += brew(seed, outer, inner, keyspace);

        // Every third rep, forge an escaping map and probe it.
        if ((r % 3) == 0) {
            seed = lcg(seed);
            Map big = forge(seed, 1200, keyspace);
            total += probe(big, seed, 30, keyspace);
            volume += static_cast<int64_t>(big.size());
        }
    }
    return total + volume;
}

int main() {
    const int64_t keyspace = 50000;
    const int64_t reps = 150;
    const int64_t outer_runs = 36;

    // Thread one LCG across every run so each `concoct` sees a distinct seed —
    // 5,400 brewed maps + 1,800 escaping forges, every one allocating,
    // rehashing, and (for the locals) freeing its internal storage.
    int64_t grand = 0;
    int64_t seed = 777767;
    for (int64_t run = 0; run < outer_runs; ++run) {
        seed = lcg(seed);
        grand += concoct(reps, keyspace, seed);
    }

    std::cout << grand << "\n";
    std::cout << (reps * outer_runs) << "\n";
    return 0;
}
