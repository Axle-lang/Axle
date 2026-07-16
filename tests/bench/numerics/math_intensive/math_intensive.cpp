// Math kernel — equivalent to math_intensive.axle / math_intensive.rs.
// Same N, same accumulators, same output lines.
//
// Compile with:
//   clang++ -O3 -std=c++17 -o math_intensive_cpp_o3 math_intensive.cpp

#include <cmath>
#include <cstdint>
#include <cstdio>

int main() {
    constexpr int N = 3400000;

    double trig_sum = 0.0;
    double exp_sum  = 0.0;
    double mix_sum  = 0.0;
    for (int i = 0; i < N; ++i) {
        double x = (double)(i + 1) * 0.0001;
        double s = std::sin(x);
        double c = std::cos(x);
        double t = std::tan(x * 0.5);
        trig_sum += s * c + t * 0.001;

        double lg = std::log(x + 1.0);
        double ex = std::exp(-x * 0.001);
        exp_sum += lg + ex;

        double sq = std::sqrt(x + 1.0);
        double cb = std::cbrt(x + 1.0);
        double h  = std::hypot(s, c);
        double a2 = std::atan2(s, c);
        mix_sum += sq - cb + h + a2;
    }

    std::printf("%lld\n", (long long)(trig_sum * 1e9));
    std::printf("%lld\n", (long long)(exp_sum  * 1e9));
    std::printf("%lld\n", (long long)(mix_sum  * 1e9));

    std::printf("%lld\n", (long long)(std::sin(1.0)        * 1e15));
    std::printf("%lld\n", (long long)(std::cos(1.5)        * 1e15));
    std::printf("%lld\n", (long long)(std::tan(0.5)        * 1e15));
    std::printf("%lld\n", (long long)(std::sqrt(2.0)       * 1e15));
    std::printf("%lld\n", (long long)(std::cbrt(27.0)      * 1e15));
    std::printf("%lld\n", (long long)(std::exp(1.0)        * 1e15));
    std::printf("%lld\n", (long long)(std::log(2.0)        * 1e15));
    std::printf("%lld\n", (long long)(std::log10(1000.0)   * 1e15));
    std::printf("%lld\n", (long long)(std::hypot(3.0, 4.0) * 1e15));
    std::printf("%lld\n", (long long)(std::atan2(1.0, 1.0) * 1e15));

    int64_t int_sum = 0;
    for (int i = 0; i < N; ++i) {
        int64_t a = (int64_t)i - 2000000;
        int64_t b = (int64_t)i * 3 - 5000000;
        // Match Axle's `absI64`: branch-based, no wrapping at INT64_MIN
        // (inputs are bounded so the difference doesn't matter).
        int_sum += (a < 0 ? -a : a);
        int_sum += (a < b ? a : b);
        int_sum += (a > b ? a : b);
        // sign(a) with the Axle convention: 0 → 0, +x → 1, -x → -1.
        double af = (double)a;
        double s  = (af != af) ? af : (af > 0.0 ? 1.0 : (af < 0.0 ? -1.0 : 0.0));
        int_sum += (int64_t)s;
    }
    std::printf("%lld\n", (long long)int_sum);

    int64_t round_sum = 0;
    for (int i = 0; i < 1000000; ++i) {
        double x = ((double)i - 500000.0) * 0.001;
        round_sum += (int64_t)std::floor(x);
        round_sum += (int64_t)std::ceil(x);
        round_sum += (int64_t)std::trunc(x);
        // `round` returns f64 in libm; Axle's free fn casts to i64.
        round_sum += (int64_t)std::round(x);
    }
    std::printf("%lld\n", (long long)round_sum);

    // Classification sweep removed for parity with the Axle impl —
    // see comment in math_intensive.axle.

    std::printf("Done!\n");
    return 0;
}
