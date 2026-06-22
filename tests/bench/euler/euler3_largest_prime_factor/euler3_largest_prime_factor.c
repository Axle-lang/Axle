/* Project-Euler #3 generalised — largest prime factor by trial division.
 * Equivalent to euler3_largest_prime_factor.{axle,cpp,rs} — same N, same
 * i64 accumulation, same printed line.
 *
 * Compile with:
 *   clang -O3 -o euler3_c_o3 euler3_largest_prime_factor.c
 */

#include <stdint.h>
#include <stdio.h>

#define N 500000

static inline int64_t largest_prime_factor(int64_t n) {
    int64_t m = n;
    int64_t f = 1;
    int64_t d = 2;
    while (d * d <= m) {
        while (m % d == 0) {
            f = d;
            m /= d;
        }
        d += 1;
    }
    if (m > 1) {
        f = m;
    }
    return f;
}

int main(void) {
    int64_t sum = 0;
    for (int64_t n = 2; n < N; ++n) {
        sum += largest_prime_factor(n);
    }
    printf("%lld\n", (long long)sum);
    return 0;
}
