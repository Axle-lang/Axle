/* Project-Euler #1 generalised — sum of all multiples of 3 or 5 below N.
 * Explicit scan over [1, N) (no arithmetic-series shortcut) so the loop +
 * modulo throughput is what gets benchmarked.
 * Equivalent to euler1_multiples_sum.{axle,cpp,rs} — same N, same explicit
 * loop, same i64 accumulation, same printed line.
 *
 * Compile with:
 *   clang -O3 -o euler1_c_o3 euler1_multiples_sum.c
 */

#include <stdint.h>
#include <stdio.h>

#define N 250000000

int main(void) {
    int64_t sum = 0;
    for (int64_t i = 1; i < N; ++i) {
        if (i % 3 == 0 || i % 5 == 0) {
            sum += i;
        }
    }
    printf("%lld\n", (long long)sum);
    return 0;
}
