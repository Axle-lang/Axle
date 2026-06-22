/* Project-Euler #21 generalised — sum of amicable numbers below N.
 * Equivalent to euler21_amicable_sum.{axle,cpp,rs} — same N, same
 * trial-division method (NO sieve), same i64 sum, same printed line.
 *
 * Compile with:
 *   clang -O3 -o euler21_c_o3 euler21_amicable_sum.c
 */

#include <stdint.h>
#include <stdio.h>

#define N 150000

static inline int64_t proper_divisor_sum(int64_t n) {
    int64_t sum = 1;
    int64_t d = 2;
    while (d * d <= n) {
        if (n % d == 0) {
            sum += d;
            int64_t e = n / d;
            if (e != d) {
                sum += e;
            }
        }
        d += 1;
    }
    return sum;
}

int main(void) {
    int64_t total = 0;
    for (int64_t n = 2; n < N; ++n) {
        int64_t m = proper_divisor_sum(n);
        if (m != n) {
            int64_t back = proper_divisor_sum(m);
            if (back == n) {
                total += n;
            }
        }
    }
    printf("%lld\n", (long long)total);
    return 0;
}
