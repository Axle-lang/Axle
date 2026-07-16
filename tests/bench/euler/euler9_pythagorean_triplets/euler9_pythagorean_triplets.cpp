// Project-Euler #9 generalised — Pythagorean triplets by brute force.
// Genuine O(N^2) double loop; `c` recovered via an isqrt implemented
// identically across all four languages (no libm), verified with
// c*c == a*a + b*b.
// Equivalent to euler9_pythagorean_triplets.{axle,c,rs} — same N, same
// nested-loop structure, same i64 accumulation, same printed line.
//
// Compile with:
//   clang++ -O3 -std=c++17 -o euler9_cpp_o3 euler9_pythagorean_triplets.cpp

#include <cstdint>
#include <cstdio>

constexpr int64_t N = 3200;

static inline int64_t isqrt(int64_t n) {
    if (n < 2) {
        return n;
    }
    int64_t x = n;
    int64_t y = (x + 1) / 2;
    while (y < x) {
        x = y;
        y = (x + n / x) / 2;
    }
    return x;
}

int main() {
    int64_t checksum = 0;
    for (int64_t a = 1; a < N; ++a) {
        for (int64_t b = a + 1; b < N; ++b) {
            int64_t c2 = a * a + b * b;
            int64_t c = isqrt(c2);
            if (c * c == c2 && b < c && a + b + c < N) {
                checksum += a * b * c;
            }
        }
    }
    printf("%lld\n", static_cast<long long>(checksum));
    return 0;
}
