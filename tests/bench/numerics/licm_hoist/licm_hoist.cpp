// LICM micro-benchmark — C++ reference variant.
// Shared logic with licm_hoist.axle / licm_hoist.rs.
// See the .axle file for the workload description.
//
// Compile with:
//   clang++ -O3 -std=c++20 -march=native -o licm_hoist_cpp_o3 licm_hoist.cpp
//
// The trip count comes from `argc` for the reason the .axle file states: a
// constant count lets the backend close the affine recurrence `sum += C + i`,
// and the loop then never runs — the same checksum in ~1 ms, in every
// language. Read from argv, the bound is opaque and the loop body is what gets
// measured.

#include <cstdint>
#include <iostream>

// Two statements, so the call survives as a genuine call site for LICM to
// hoist rather than being inlined into `w * h` first.
static int32_t scale(int32_t a, int32_t b) {
    int32_t p = a * b;
    return p;
}

int main(int argc, char**) {
    const int64_t n = 100000000 + static_cast<int64_t>(argc);
    const int32_t w = 7;
    const int32_t h = 6;
    int64_t sum = 0;
    for (int64_t i = 0; i < n; ++i) {
        int32_t area = scale(w, h);
        int32_t term = w * h + static_cast<int32_t>(i);
        sum = sum + static_cast<int64_t>(area) + static_cast<int64_t>(term);
    }
    std::cout << sum << "\n";
    return 0;
}
