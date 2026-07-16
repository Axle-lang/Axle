// Intensive HashSet benchmark — C++ reference variant.
// Shared logic with hashset_intensive.axle / hashset_intensive.rs.
// See the .axle file for the workload description.
//
// Compile with:
//   clang++ -O3 -std=c++17 -o hashset_intensive_cpp_o3 hashset_intensive.cpp

#include <cstdint>
#include <iostream>
#include <unordered_set>

int main() {
    const int64_t inserts    = 2000000;
    const int64_t probes     = 2000000;
    const int64_t cycles     = 500000;
    const int64_t keyspace   = 800000;
    const int64_t probespace = 1600000;

    std::unordered_set<int64_t> s;

    int64_t seed = 12345;
    for (int64_t i = 0; i < inserts; ++i) {
        seed = (seed * 48271) % 2147483647;
        s.insert(seed % keyspace);
    }
    std::cout << static_cast<int64_t>(s.size()) << "\n";

    int64_t checksum = 0;
    for (int64_t j = 0; j < probes; ++j) {
        int64_t probe = (j * 31) % probespace;
        if (s.find(probe) != s.end()) {
            checksum += probe;
        } else {
            checksum += 1;
        }
    }
    std::cout << checksum << "\n";

    int64_t seed_rm = 99999;
    for (int64_t r = 0; r < cycles; ++r) {
        seed_rm = (seed_rm * 48271) % 2147483647;
        s.erase(seed_rm % keyspace);
    }

    int64_t seed_add = 77777;
    for (int64_t p = 0; p < cycles; ++p) {
        seed_add = (seed_add * 48271) % 2147483647;
        s.insert(seed_add % keyspace);
    }
    std::cout << static_cast<int64_t>(s.size()) << "\n";
    return 0;
}
