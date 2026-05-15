// Intensive HashMap benchmark — C++ reference variant.
// Shared logic with hashmap_intensive.axle / hashmap_intensive.rs.
// See the .axle file for the workload description.

#include <cstdint>
#include <iostream>
#include <unordered_map>

int main() {
    const int64_t inserts  = 2000000;
    const int64_t lookups  = 2000000;
    const int64_t keyspace = 800000;

    std::unordered_map<int64_t, int64_t> m;

    int64_t seed = 12345;
    for (int64_t i = 0; i < inserts; ++i) {
        seed = (seed * 48271) % 2147483647;
        int64_t key = seed % keyspace;
        int64_t val = seed % 100000;
        m[key] = val;
    }

    int64_t sum = 0;
    for (int64_t j = 0; j < lookups; ++j) {
        int64_t k = j % keyspace;
        auto it = m.find(k);
        if (it != m.end()) {
            sum += it->second;
        }
    }

    std::cout << static_cast<int64_t>(m.size()) << "\n";
    std::cout << sum << "\n";
    return 0;
}
