// Intensive ArrayList benchmark — C++ reference variant.
// Shared logic with arraylist_intensive.axle / arraylist_intensive.rs.
// See the .axle file for the workload description.
//
// Compile with:
//   clang++ -O3 -std=c++17 -o arraylist_intensive_cpp_o3 arraylist_intensive.cpp

#include <cstdint>
#include <iostream>
#include <vector>

int main() {
    const int64_t inserts = 2000000;
    const int64_t reads   = 2000000;
    const int64_t writes  = 500000;

    std::vector<int64_t> v;

    int64_t seed = 12345;
    for (int64_t i = 0; i < inserts; ++i) {
        seed = (seed * 48271) % 2147483647;
        v.push_back(seed % 100000);
    }
    int64_t size64 = static_cast<int64_t>(v.size());
    std::cout << size64 << "\n";

    int64_t seed_r = 33333;
    int64_t sum1 = 0;
    for (int64_t j = 0; j < reads; ++j) {
        seed_r = (seed_r * 48271) % 2147483647;
        int64_t idx = seed_r % size64;
        sum1 += v[idx];
    }
    std::cout << sum1 << "\n";

    int64_t seed_w = 55555;
    for (int64_t w = 0; w < writes; ++w) {
        seed_w = (seed_w * 48271) % 2147483647;
        int64_t widx = seed_w % size64;
        int64_t wval = seed_w % 100000;
        v[widx] = wval;
    }

    int64_t seed_r2 = 99999;
    int64_t sum2 = 0;
    for (int64_t k = 0; k < reads; ++k) {
        seed_r2 = (seed_r2 * 48271) % 2147483647;
        int64_t kidx = seed_r2 % size64;
        sum2 += v[kidx];
    }
    std::cout << sum2 << "\n";
    return 0;
}
