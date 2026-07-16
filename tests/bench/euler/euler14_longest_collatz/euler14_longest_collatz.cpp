// Project-Euler #14 generalised — longest Collatz chain under N.
// No memoization (compute-bound); the chain value is i64 (3n+1 overflows
// i32). Strict `>` keeps the smallest starter on a tie.
// Equivalent to euler14_longest_collatz.{axle,c,rs} — same N, same kernel,
// same tie-break, same two printed lines.
//
// Compile with:
//   clang++ -O3 -std=c++17 -o euler14_cpp_o3 euler14_longest_collatz.cpp

#include <cstdint>
#include <cstdio>

constexpr int64_t N = 2000000;

static inline int64_t collatz_length(int64_t start) {
    int64_t n = start;
    int64_t steps = 0;
    while (n > 1) {
        if (n % 2 == 0) {
            n = n / 2;
        } else {
            n = 3 * n + 1;
        }
        steps += 1;
    }
    return steps;
}

int main() {
    int64_t best_start = 1;
    int64_t best_len = 0;
    for (int64_t s = 1; s < N; ++s) {
        int64_t len = collatz_length(s);
        if (len > best_len) {
            best_len = len;
            best_start = s;
        }
    }
    printf("%lld\n", static_cast<long long>(best_start));
    printf("%lld\n", static_cast<long long>(best_len));
    return 0;
}
