// Project-Euler #23 generalised — integers not expressible as the sum of
// two abundant numbers, up to a raised limit.
// Divisor-sum sieve, then a dense list of abundants, then every pair
// a <= b with a + b <= limit stamping `reachable`, then a linear sweep of
// the unstamped indices. Phase 3 (~3e8 pair iterations) dominates.
// The printed total is the P23 answer for every limit at or above 28123.
// Equivalent to euler23_non_abundant_sums.{axle,rs} — same limit, same
// three phases, same pair order, same printed line.
//
// Uses C headers + calloc rather than the STL so the build works with any
// clang/gcc.
//
// Compile with:
//   clang++ -O3 -std=c++17 -o euler23_cpp_o3 euler23_non_abundant_sums.cpp

#include <cstdint>
#include <cstdio>
#include <cstdlib>

constexpr int32_t LIMIT = 100000;
constexpr int32_t ABUNDANT_CAP = 26000;

int main() {
    int* divisor_sum = static_cast<int*>(calloc(LIMIT + 1, sizeof(int)));
    for (int32_t i = 1; i <= LIMIT / 2; ++i) {
        for (int32_t j = 2 * i; j <= LIMIT; j += i) {
            divisor_sum[j] += i;
        }
    }

    int* abundant = static_cast<int*>(calloc(ABUNDANT_CAP, sizeof(int)));
    int32_t na = 0;
    for (int32_t k = 12; k <= LIMIT; ++k) {
        if (divisor_sum[k] > k) {
            abundant[na] = k;
            na += 1;
        }
    }

    unsigned char* reachable =
        static_cast<unsigned char*>(calloc(LIMIT + 1, sizeof(unsigned char)));
    for (int32_t a = 0; a < na; ++a) {
        for (int32_t b = a; b < na; ++b) {
            int32_t sum = abundant[a] + abundant[b];
            if (sum > LIMIT) {
                break;
            }
            reachable[sum] = 1;
        }
    }

    int64_t total = 0;
    for (int32_t m = 1; m <= LIMIT; ++m) {
        if (reachable[m] == 0) {
            total += static_cast<int64_t>(m);
        }
    }

    printf("%lld\n", static_cast<long long>(total));
    return 0;
}
