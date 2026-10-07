// HashMap<i64, i64> stress test — C++ reference variant.
// Shared logic with hashmap_int.axle / hashmap_int.rs.
// See the .axle file for the workload description.
//
// Compile with:
//   clang++ -O3 -std=c++20 -march=native -o hashmap_int_cpp_o3 hashmap_int.cpp
//
// **This row is a third hash, not a third hash table.** libstdc++'s
// `std::hash<int64_t>` is the identity, unkeyed: it costs nothing and is not
// HashDoS-resistant. Axle's integer path inlines `splitmix64(x ^ k0) ^ k1` off
// a process-random seed and Rust's `RandomState` runs keyed SipHash-1-3, so
// the three differ in what they spend *before* the table. Read it as the
// table's cost under each language's cheapest legitimate integer hash — and
// read `hashmap_string` for the comparison where all three run a keyed hash.

#include <cstdint>
#include <iostream>
#include <unordered_map>

int main() {
    const int64_t inserts = 2000000;
    const int64_t lookups = 2000000;
    const int64_t keyspace = 800000;

    std::unordered_map<int64_t, int64_t> m;

    int64_t seed = 12345;
    for (int64_t i = 0; i < inserts; ++i) {
        seed = (seed * 48271) % 2147483647;
        m[seed % keyspace] = seed % 100000;
    }

    int64_t sum = 0;
    for (int64_t j = 0; j < lookups; ++j) {
        auto it = m.find(j % keyspace);
        if (it != m.end()) {
            sum += it->second;
        }
    }

    std::cout << static_cast<int64_t>(m.size()) << "\n";
    std::cout << sum << "\n";
    return 0;
}
