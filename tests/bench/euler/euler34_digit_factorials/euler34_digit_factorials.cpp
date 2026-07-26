// Project-Euler #34 generalised — numbers equal to the sum of the
// factorials of their own digits, scanned well past the mathematical
// bound.
// Each digit's factorial is recomputed by a small multiply loop rather
// than tabulated — that recomputation inside the digit loop is the
// measured kernel. The scan runs to 10 million, above the 7 * 9! ceiling,
// so count and sum are the complete P34 answer.
// Equivalent to euler34_digit_factorials.{axle,rs} — same N, same
// recomputed factorial, same two printed lines (count, then sum).
//
// Compile with:
//   clang++ -O3 -std=c++17 -o euler34_cpp_o3 euler34_digit_factorials.cpp

#include <cstdint>
#include <cstdio>

constexpr int32_t N = 10000000;

static inline int32_t factorial(int32_t n) {
    int32_t f = 1;
    for (int32_t i = 2; i <= n; ++i) {
        f *= i;
    }
    return f;
}

static inline int32_t digit_factorial_sum(int32_t n) {
    int32_t total = 0;
    int32_t x = n;
    while (x > 0) {
        total += factorial(x % 10);
        x = x / 10;
    }
    return total;
}

int main() {
    int64_t count = 0;
    int64_t total = 0;
    for (int32_t n = 3; n < N; ++n) {
        if (digit_factorial_sum(n) == n) {
            count += 1;
            total += static_cast<int64_t>(n);
        }
    }
    printf("%lld\n", static_cast<long long>(count));
    printf("%lld\n", static_cast<long long>(total));
    return 0;
}
