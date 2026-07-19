// Bit-twiddling stress test — equivalent to bits_intensive.axle /
// bits_intensive.rs.
//
// Uses GCC / Clang / MSVC intrinsics (`__builtin_popcountll`,
// `__builtin_clzll`, `__builtin_ctzll`, `__builtin_bswap64`,
// `_rotl64`) which lower to single-instruction popcnt / lzcnt /
// tzcnt / bswap / rol on x86-64. Axle's `std::core::bits` counterparts
// route through the matching compiler intrinsic too (see
// `crates/5-stdlib/axle_stdlib/axle/core/bits.axle`), so this bench measures
// three languages hitting the same native instructions.
//
// Compile with:
//   clang++ -O3 -std=c++17 -o bits_intensive_cpp_o3 bits_intensive.cpp

#include <stdint.h>
#include <stdio.h>

#ifdef _MSC_VER
  #include <intrin.h>
  static inline uint64_t rotl64(uint64_t x, int k) { return _rotl64(x, k); }
#else
  static inline uint64_t rotl64(uint64_t x, int k) {
      return (x << k) | (x >> (64 - k));
  }
#endif

// Portable bit reverse — no single-instruction equivalent on
// x86-64. Same algorithm as Axle's `bitReverse64`.
static inline uint64_t reverse_bits64(uint64_t x) {
    uint64_t r = 0;
    for (int i = 0; i < 64; ++i) {
        r |= ((x >> i) & 1ULL) << (63 - i);
    }
    return r;
}

int main() {
    const int N = 5'000'000;
    const uint64_t mul = 6364136223846793005ULL;
    const uint64_t add = 1442695040888963407ULL;
    uint64_t state = 12345ULL;
    int64_t acc = 0;
    for (int i = 0; i < N; ++i) {
        state = state * mul + add;
        uint64_t x = state;
#ifdef _MSC_VER
        acc += (int64_t)__popcnt64(x);
        unsigned long lz, tz;
        if (_BitScanReverse64(&lz, x))      acc += (int64_t)(63 - lz);
        else                                 acc += 64;
        if (_BitScanForward64(&tz, x))      acc += (int64_t)tz;
        else                                 acc += 64;
        acc ^= (int64_t)_byteswap_uint64(x);
#else
        acc += (int64_t)__builtin_popcountll(x);
        acc += (int64_t)(x == 0 ? 64 : __builtin_clzll(x));
        acc += (int64_t)(x == 0 ? 64 : __builtin_ctzll(x));
        acc ^= (int64_t)__builtin_bswap64(x);
#endif
        acc ^= (int64_t)rotl64(x, 17);
        acc ^= (int64_t)reverse_bits64(x);
    }
    printf("%lld\n", (long long)acc);
    return 0;
}
