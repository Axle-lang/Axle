// Project-Euler #12 generalised — divisor counts of triangular numbers.
// Equivalent to euler12_divisor_counts.{axle,c,rs} — same M, same i64
// accumulation, same two printed lines (max divisor count, checksum).
//
// Compile with:
//   clang++ -O3 -std=c++17 -o euler12_cpp_o3 euler12_divisor_counts.cpp

#include <cstdint>
#include <cstdio>

constexpr int64_t M = 13000;

static inline int64_t divisor_count(int64_t t) {
    int64_t count = 0;
    int64_t d = 1;
    while (d * d <= t) {
        if (t % d == 0) {
            if (d * d == t) {
                count += 1;
            } else {
                count += 2;
            }
        }
        d += 1;
    }
    return count;
}

int main() {
    int64_t max_count = 0;
    int64_t checksum = 0;
    for (int64_t k = 1; k <= M; ++k) {
        int64_t t = k * (k + 1) / 2;
        int64_t c = divisor_count(t);
        checksum += c;
        if (c > max_count) {
            max_count = c;
        }
    }
    printf("%lld\n", static_cast<long long>(max_count));
    printf("%lld\n", static_cast<long long>(checksum));
    return 0;
}
