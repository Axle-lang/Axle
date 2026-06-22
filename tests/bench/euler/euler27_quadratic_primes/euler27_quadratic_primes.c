/* Project-Euler #27 generalised — longest prime chain from n²+a·n+b.
 * Equivalent to euler27_quadratic_primes.{axle,cpp,rs} — same A, same B,
 * same iteration order, same primality test, same two printed lines
 * (best product, max chain length).
 *
 * Compile with:
 *   clang -O3 -o euler27_c_o3 euler27_quadratic_primes.c
 */

#include <stdint.h>
#include <stdio.h>

#define A 2200
#define B 2200

static inline int is_prime(int64_t v) {
    if (v < 2) {
        return 0;
    }
    if (v < 4) {
        return 1;
    }
    if (v % 2 == 0) {
        return 0;
    }
    int64_t d = 3;
    while (d * d <= v) {
        if (v % d == 0) {
            return 0;
        }
        d += 2;
    }
    return 1;
}

int main(void) {
    int64_t best_product = 0;
    int64_t max_chain = 0;
    for (int64_t a = -A; a <= A; ++a) {
        for (int64_t b = -B; b <= B; ++b) {
            int64_t n = 0;
            int64_t len = 0;
            while (is_prime(n * n + a * n + b) == 1) {
                len += 1;
                n += 1;
            }
            if (len > max_chain) {
                max_chain = len;
                best_product = a * b;
            }
        }
    }
    printf("%lld\n", (long long)best_product);
    printf("%lld\n", (long long)max_chain);
    return 0;
}

