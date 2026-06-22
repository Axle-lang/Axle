/* Project-Euler #7 generalised — the K-th prime by trial division.
 * Equivalent to euler7_nth_prime.{axle,cpp,rs} — same K, same algorithm,
 * same printed prime.
 *
 * Compile with:
 *   clang -O3 -o euler7_c_o3 euler7_nth_prime.c
 */

#include <stdint.h>
#include <stdio.h>

#define K 100000

static inline int is_prime(int64_t n) {
    if (n < 2) {
        return 0;
    }
    if (n % 2 == 0) {
        return n == 2;
    }
    for (int64_t d = 3; d * d <= n; d += 2) {
        if (n % d == 0) {
            return 0;
        }
    }
    return 1;
}

int main(void) {
    int64_t count = 0;
    int64_t cand = 1;
    int64_t prime = 2;
    while (count < K) {
        cand += 1;
        if (is_prime(cand)) {
            count += 1;
            prime = cand;
        }
    }
    printf("%lld\n", (long long)prime);
    return 0;
}
