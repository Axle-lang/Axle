// Project-Euler #10 generalised — sum of all primes below N via the
// Sieve of Eratosthenes.
// Equivalent to euler10_sum_primes_sieve.{axle,c,rs} — same N, same sieve
// bounds (i*i < N), same i64 sum, same printed value.
//
// Index variables are int32 (every value stays below 2^31); only the
// prime sum is int64. Same shape across all four languages. Uses C headers
// + calloc rather than the STL so the build works with any clang/gcc.
//
// Compile with:
//   clang++ -O3 -std=c++17 -o euler10_cpp_o3 euler10_sum_primes_sieve.cpp

#include <cstdint>
#include <cstdio>
#include <cstdlib>

constexpr int32_t N = 27000000;

int main() {
    // 0 = prime candidate, 1 = composite. calloc zeroes every entry.
    int* sieve = static_cast<int*>(calloc(N, sizeof(int)));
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
            sum += static_cast<int64_t>(k);
        }
    }

    printf("%lld\n", static_cast<long long>(sum));
    return 0;
}
