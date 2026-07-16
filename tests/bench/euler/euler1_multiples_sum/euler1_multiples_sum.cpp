// Project-Euler #1 generalised — sum of all multiples of 3 or 5 below N.
// Explicit scan over [1, N) (no arithmetic-series shortcut).
// Equivalent to euler1_multiples_sum.{axle,c,rs} — same N, same explicit
// loop, same i64 accumulation, same printed line.
//
// Compile with:
//   clang++ -O3 -std=c++17 -o euler1_cpp_o3 euler1_multiples_sum.cpp

#include <cstdint>
#include <cstdio>

constexpr int64_t N = 250000000;

int main() {
    int64_t sum = 0;
    for (int64_t i = 1; i < N; ++i) {
        if (i % 3 == 0 || i % 5 == 0) {
            sum += i;
        }
    }
    printf("%lld\n", static_cast<long long>(sum));
    return 0;
}
