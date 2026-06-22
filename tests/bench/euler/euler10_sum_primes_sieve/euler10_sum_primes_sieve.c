/* Project-Euler #10 generalised — sum of all primes below N via the
 * Sieve of Eratosthenes.
 * Equivalent to euler10_sum_primes_sieve.{axle,cpp,rs} — same N, same
 * sieve bounds (i*i < N), same i64 sum, same printed value.
 *
 * Index variables are int32 (every value stays below 2^31); only the
 * prime sum is int64. Same shape across all four languages.
 *
 * Compile with:
 *   clang -O3 -o euler10_c_o3 euler10_sum_primes_sieve.c
 */

#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

#define N 27000000

int main(void) {
    /* 0 = prime candidate, 1 = composite. calloc zeroes every entry. */
    int* sieve = (int*)calloc(N, sizeof(int));
    sieve[0] = 1;
    sieve[1] = 1;

    for (int32_t i = 2; i * i < N; ++i) {
        if (sieve[i] == 0) {
            for (int32_t j = i * i; j < N; j += i) {
                sieve[j] = 1;
            }
        }
    }

    int64_t sum = 0;
    for (int32_t k = 2; k < N; ++k) {
        if (sieve[k] == 0) {
            sum += (int64_t)k;
        }
    }

    printf("%lld\n", (long long)sum);
    return 0;
}
