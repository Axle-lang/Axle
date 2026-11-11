/* Trilinear light-probe lookups in a 48 x 48 x 48 grid of RGB f32 probes
 * (1.3 MB of interleaved floats). Each sample is a hashed position inside the
 * grid; the lookup floors it to a cell (clamped to the last cell), reads the
 * eight corner probes for all three channels, and blends them with seven
 * lerps per channel.
 * Stresses: indexed gathers from a 3D array (24 loads per sample, bounds
 * checks in Axle), index arithmetic in i32, f32 lerp chains.
 * One line: the sums of the quantised R, G and B results (x 1024,
 * truncated).
 * Equivalent to probe_trilinear.{axle,c,rs}.
 *
 * Compile with:
 *   clang++ -O3 -std=c++17 -ffp-contract=off -fno-math-errno -o probe_trilinear_cpp_o3 probe_trilinear.cpp
 */

#include <cstdint>
#include <cstdio>
#include <cstdlib>

#define F(x) ((float)(x))

#define D 48
#define N_SAMPLES 40000000u

static const float INV24 = F(5.9604644775390625e-8);

static inline uint32_t hash32(uint32_t x) {
    uint32_t h = x;
    h = h ^ (h >> 16);
    h = h * 0x7feb352du;
    h = h ^ (h >> 15);
    h = h * 0x846ca68bu;
    h = h ^ (h >> 16);
    return h;
}

static inline float unit(uint32_t h) {
    return (float)(h >> 8) * INV24;
}

static inline float lerp(float a, float b, float t) {
    return a + (b - a) * t;
}

static inline int32_t cell(float p) {
    int32_t i = (int32_t)p;
    return i > D - 2 ? D - 2 : i;
}

static inline float trilinear(const float *probes, int32_t i000, float tx, float ty, float tz, int32_t c) {
    int32_t sx = 3;
    int32_t sy = D * 3;
    int32_t sz = D * D * 3;
    float c00 = lerp(probes[i000 + c], probes[i000 + sx + c], tx);
    float c10 = lerp(probes[i000 + sy + c], probes[i000 + sy + sx + c], tx);
    float c01 = lerp(probes[i000 + sz + c], probes[i000 + sz + sx + c], tx);
    float c11 = lerp(probes[i000 + sz + sy + c], probes[i000 + sz + sy + sx + c], tx);
    float c0 = lerp(c00, c10, ty);
    float c1 = lerp(c01, c11, ty);
    return lerp(c0, c1, tz);
}

int main(void) {
    float *probes = (float *)calloc((size_t)D * D * D * 3, sizeof(float));
    for (int32_t i = 0; i < D * D * D * 3; ++i) {
        probes[i] = unit(hash32((uint32_t)i + 0x5b000000u)) * F(4.0);
    }

    int64_t sr = 0;
    int64_t sg = 0;
    int64_t sb = 0;
    for (uint32_t i = 0; i < N_SAMPLES; ++i) {
        uint32_t k = i * 4u;
        float x = unit(hash32(k + 1u)) * F(47.0);
        float y = unit(hash32(k + 2u)) * F(47.0);
        float z = unit(hash32(k + 3u)) * F(47.0);
        int32_t ix = cell(x);
        int32_t iy = cell(y);
        int32_t iz = cell(z);
        float tx = x - (float)ix;
        float ty = y - (float)iy;
        float tz = z - (float)iz;
        int32_t i000 = ((iz * D + iy) * D + ix) * 3;
        sr += (int64_t)(trilinear(probes, i000, tx, ty, tz, 0) * F(1024.0));
        sg += (int64_t)(trilinear(probes, i000, tx, ty, tz, 1) * F(1024.0));
        sb += (int64_t)(trilinear(probes, i000, tx, ty, tz, 2) * F(1024.0));
    }
    printf("%lld %lld %lld\n", (long long)sr, (long long)sg, (long long)sb);
    free(probes);
    return 0;
}
