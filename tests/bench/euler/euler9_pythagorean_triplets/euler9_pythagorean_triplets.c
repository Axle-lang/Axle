/* Project-Euler #9 generalised — Pythagorean triplets by brute force.
 * Genuine O(N^2) double loop; `c` recovered via an isqrt implemented
 * identically across all four languages (no libm) and verified with
 * c*c == a*a + b*b, so the checksum is byte-identical.
 * Equivalent to euler9_pythagorean_triplets.{axle,cpp,rs} — same N, same
 * nested-loop structure, same i64 accumulation, same printed line.
 *
 * Compile with:
 *   clang -O3 -o euler9_c_o3 euler9_pythagorean_triplets.c
 */

#include <stdint.h>
#include <stdio.h>

#define N 3200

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

int main(void) {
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
    printf("%lld\n", (long long)checksum);
    return 0;
}
