// The all-distinct half of the string-keyed HashMap comparison — C++
// reference variant. Shared logic with hashmap_string_owned.axle /
// hashmap_string_owned.rs. See the .axle file for the workload description.
//
// Compile with:
//   clang++ -O3 -std=c++20 -march=native -o hashmap_string_owned_cpp_o3 hashmap_string_owned.cpp
//
// `keyspace == inserts`, so every one of the 500,000 puts stores and copies its
// key — the count the bench exists to report. All three pay it at the call
// site: `m[keys[i]] = v` copies into the node, Axle's `container_acquire`
// inserts `__string_clone`, and the Rust reference writes `keys[i].clone()`.

#include <cstdint>
#include <iostream>
#include <string>
#include <unordered_map>
#include <vector>

int main() {
    const int64_t inserts = 500000;
    const int64_t lookups = 500000;
    const int64_t keyspace = 500000;

    std::vector<std::string> keys;
    keys.reserve(static_cast<size_t>(keyspace));
    for (int64_t p = 0; p < keyspace; ++p) {
        keys.push_back(std::to_string(p));
    }

    std::unordered_map<std::string, int64_t> m;

    for (int64_t i = 0; i < inserts; ++i) {
        m[keys[i]] = i % 100000;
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
