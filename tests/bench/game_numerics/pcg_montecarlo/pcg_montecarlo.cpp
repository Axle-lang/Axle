/* PCG32 (XSH-RR) driving four Monte-Carlo estimators at once, an
 * integer + f64 mix: pi by the quarter-circle hit count, the integral of
 * 1/(1+x^2) over [0,1] (a division per sample), the mean of z^3 for a cosine
 * hemisphere sample z = sqrt(1-v) (a sqrt per sample), and a 6-bucket
 * histogram of a bounded-integer draw (multiply-shift, no modulo). Three
 * generator calls per iteration.
 * Stresses: 64-bit multiply-add state update, 32-bit rotate by a variable
 * count, u32 -> f64 conversion, f64 sqrt and division, a data-dependent
 * counter, a tiny array update (bounds check in Axle).
 * One line: circle hits, the quantised 1/(1+x^2) sum and z^3 sum
 * (x 1000, truncated), then the six histogram counts.
 * Equivalent to pcg_montecarlo.{axle,c,rs}.
 *
 * Compile with:
 *   clang++ -O3 -std=c++17 -ffp-contract=off -fno-math-errno -o pcg_montecarlo_cpp_o3 pcg_montecarlo.cpp
 */

#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>

#define N_ITER 300000000

static const uint64_t PCG_MULT = 6364136223846793005ull;
static const uint64_t PCG_INC = 1442695040888963407ull;
static const double INV32 = 2.3283064365386963e-10;

typedef struct {
    uint64_t state;
} Pcg;

static inline uint32_t pcg_next(Pcg *g) {
    uint64_t old = g->state;
    g->state = old * PCG_MULT + PCG_INC;
    uint32_t xs = (uint32_t)(((old >> 18) ^ old) >> 27);
    uint32_t rot = (uint32_t)(old >> 59);
    return (xs >> rot) | (xs << ((0u - rot) & 31u));
}

static inline double pcg_unit(Pcg *g) {
    return (double)pcg_next(g) * INV32;
}

int main(void) {
    Pcg g;
    g.state = 0x853c49e6748fea9bull;
    int64_t *hist = (int64_t *)calloc(6, sizeof(int64_t));
    int64_t inside = 0;
    double sum_f = 0.0;
    double sum_z3 = 0.0;

    for (int64_t i = 0; i < N_ITER; ++i) {
        double u = pcg_unit(&g);
        double v = pcg_unit(&g);
        if (u * u + v * v < 1.0) {
            inside += 1;
        }
        sum_f += 1.0 / (1.0 + u * u);
        double z = sqrt(1.0 - v);
        sum_z3 += z * z * z;
        uint32_t d = pcg_next(&g);
        int32_t bucket = (int32_t)(((uint64_t)d * 6ull) >> 32);
        hist[bucket] += 1;
    }
    printf("%lld %lld %lld %lld %lld %lld %lld %lld %lld\n", (long long)inside,
           (long long)(sum_f * 1000.0), (long long)(sum_z3 * 1000.0), (long long)hist[0],
           (long long)hist[1], (long long)hist[2], (long long)hist[3], (long long)hist[4],
           (long long)hist[5]);
    free(hist);
    return 0;
}
