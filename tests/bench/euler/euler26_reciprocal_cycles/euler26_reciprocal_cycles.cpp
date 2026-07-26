// Project-Euler #26 generalised — longest recurring cycle in 1/d.
// The cycle length is the multiplicative order of 10 mod d after every
// factor of 2 and 5 is stripped, found by iterating r = (r * 10) % d
// until r returns to 1 — a serial chain of variable-divisor modulos that
// no compiler can strength-reduce. Strict `>` keeps the smallest d on a
// tie. Prints the best d, then its cycle length.
// Equivalent to euler26_reciprocal_cycles.{axle,rs} — same N, same
// factor-stripping, same order loop, same tie-break, same two lines.
//
// Compile with:
//   clang++ -O3 -std=c++17 -o euler26_cpp_o3 euler26_reciprocal_cycles.cpp

#include <cstdint>
#include <cstdio>

constexpr int32_t N = 12000;

static inline int32_t cycle_length(int32_t d_orig) {
    int32_t d = d_orig;
    while (d % 2 == 0) {
        d = d / 2;
    }
    while (d % 5 == 0) {
        d = d / 5;
    }
    if (d == 1) {
        return 0;
    }
    int32_t r = 10 % d;
    int32_t k = 1;
    while (r != 1) {
        r = (r * 10) % d;
        k += 1;
    }
    return k;
}

int main() {
    int32_t best_d = 0;
    int32_t best_len = 0;
    for (int32_t d = 2; d < N; ++d) {
        int32_t len = cycle_length(d);
        if (len > best_len) {
            best_len = len;
            best_d = d;
        }
    }
    printf("%d\n", best_d);
    printf("%d\n", best_len);
    return 0;
}
