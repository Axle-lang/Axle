// HashMap<string, i64> stress test — C++ reference variant.
// Shared logic with hashmap_string.axle / hashmap_string.rs.
// See the .axle file for the workload description.
//
// Compile with:
//   clang++ -O3 -std=c++20 -march=native -o hashmap_string_cpp_o3 hashmap_string.cpp
//
// The table family differs: libstdc++'s node-based chained buckets against
// Axle's SwissTable and hashbrown's open addressing. The key is copied at the
// call site on all three sides.

#include <cstdint>
#include <iostream>
#include <string>
#include <unordered_map>
#include <vector>

int main() {
    const int64_t inserts = 500000;
    const int64_t lookups = 500000;
    const int64_t keyspace = 200000;

    std::vector<std::string> keys;
    keys.reserve(static_cast<size_t>(keyspace));
    for (int64_t p = 0; p < keyspace; ++p) {
        keys.push_back(std::to_string(p));
    }

    std::unordered_map<std::string, int64_t> m;

    int64_t seed = 12345;
    for (int64_t i = 0; i < inserts; ++i) {
        seed = (seed * 48271) % 2147483647;
        m[keys[seed % keyspace]] = seed % 100000;
    }

    int64_t sum = 0;
    for (int64_t j = 0; j < lookups; ++j) {
        auto it = m.find(keys[j % keyspace]);
        if (it != m.end()) {
            sum += it->second;
        }
    }

    std::cout << static_cast<int64_t>(m.size()) << "\n";
    std::cout << sum << "\n";
    return 0;
}
