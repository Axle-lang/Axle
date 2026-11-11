/* 2D value noise and fractal Brownian motion: an integer-hash lattice,
 * smoothstep interpolation, five octaves (lacunarity 2, gain 0.5), sampled on
 * a 1024 x 1024 grid for several passes, each pass shifted by a whole number
 * of lattice cells. Stresses: integer hashing feeding float lerps, a hand
 * written floor, f32 multiply-add chains, and a call tree of small functions
 * (noise -> lattice -> hash) the optimiser has to flatten.
 * One line: sum of the quantised fbm values (x 65536, truncated), then the
 * largest quantised value seen.
 * Equivalent to fbm_noise.{axle,c,rs}.
 *
 * Compile with:
 *   clang++ -O3 -std=c++17 -ffp-contract=off -fno-math-errno -o fbm_noise_cpp_o3 fbm_noise.cpp
 */

#include <cstdint>
#include <cstdio>

#define F(x) ((float)(x))

#define SIZE 1024
#define PASSES 16
#define OCTAVES 5

static const float INV24 = F(5.9604644775390625e-8);
static const float STEP = F(0.015625);

static inline uint32_t hash32(uint32_t x) {
    uint32_t h = x;
    h = h ^ (h >> 16);
    h = h * 0x7feb352du;
    h = h ^ (h >> 15);
    h = h * 0x846ca68bu;
    h = h ^ (h >> 16);
    return h;
}

static inline int32_t ifloor(float x) {
    int32_t t = (int32_t)x;
    if ((float)t > x) {
        return t - 1;
    }
    return t;
}

static inline float lattice(int32_t ix, int32_t iy, uint32_t oct) {
    uint32_t h = hash32(((uint32_t)ix * 0x27d4eb2du) ^ ((uint32_t)iy * 0x165667b1u) ^ (oct * 0x9e3779b9u));
    return (float)(h >> 8) * INV24;
}

static inline float smooth(float t) {
    return t * t * (F(3.0) - F(2.0) * t);
}

static inline float lerp(float a, float b, float t) {
    return a + (b - a) * t;
}

static inline float noise(float x, float y, uint32_t oct) {
    int32_t ix = ifloor(x);
    int32_t iy = ifloor(y);
    float sx = smooth(x - (float)ix);
    float sy = smooth(y - (float)iy);
    float v00 = lattice(ix, iy, oct);
    float v10 = lattice(ix + 1, iy, oct);
    float v01 = lattice(ix, iy + 1, oct);
    float v11 = lattice(ix + 1, iy + 1, oct);
    return lerp(lerp(v00, v10, sx), lerp(v01, v11, sx), sy);
}

static inline float fbm(float x, float y) {
    float sum = F(0.0);
    float amp = F(0.5);
    float freq = F(1.0);
    for (uint32_t o = 0; o < OCTAVES; ++o) {
        sum += amp * noise(x * freq, y * freq, o);
        freq = freq * F(2.0);
        amp = amp * F(0.5);
    }
    return sum;
}

int main(void) {
    int64_t total = 0;
    int64_t best = 0;
    for (int32_t pass = 0; pass < PASSES; ++pass) {
        float off = (float)(pass * 7);
        for (int32_t py = 0; py < SIZE; ++py) {
            float y = (float)py * STEP + off;
            for (int32_t px = 0; px < SIZE; ++px) {
                float x = (float)px * STEP + off;
                int64_t q = (int64_t)(fbm(x, y) * F(65536.0));
                total += q;
                if (q > best) {
                    best = q;
                }
            }
        }
    }
    printf("%lld %lld\n", (long long)total, (long long)best);
    return 0;
}
