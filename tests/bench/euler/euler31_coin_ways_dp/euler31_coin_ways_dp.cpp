// Project-Euler #31 generalised — coin-change ways to a very large
// target, counted modulo 1e9+7.
// Unbounded-knapsack DP: eight passes over a 40 MB int64 array doing
// ways[amount] += ways[amount - coin] at unit stride — sequential memory
// bandwidth plus one constant-divisor modulo per step. The true count
// overflows any fixed-width integer, so the printed value is the DP
// fingerprint mod 1e9+7, identical in all three languages.
// Equivalent to euler31_coin_ways_dp.{axle,rs} — same target, same coin
// order, same modulus, same printed line.
//
// Uses C headers + calloc rather than the STL so the build works with any
// clang/gcc.
//
// Compile with:
//   clang++ -O3 -std=c++17 -o euler31_cpp_o3 euler31_coin_ways_dp.cpp

#include <cstdint>
#include <cstdio>
#include <cstdlib>

constexpr int32_t TARGET = 5000000;
constexpr int64_t MODULUS = 1000000007;

int main() {
    const int32_t coins[8] = {1, 2, 5, 10, 20, 50, 100, 200};
    int64_t* ways = static_cast<int64_t*>(calloc(TARGET + 1, sizeof(int64_t)));
    ways[0] = 1;

    for (int32_t c = 0; c < 8; ++c) {
        int32_t coin = coins[c];
        for (int32_t amount = coin; amount <= TARGET; ++amount) {
            ways[amount] = (ways[amount] + ways[amount - coin]) % MODULUS;
        }
    }

    printf("%lld\n", static_cast<long long>(ways[TARGET]));
    return 0;
}
