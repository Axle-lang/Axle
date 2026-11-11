/* Tone mapping and sRGB encoding of an HDR f32 buffer. A 1024 x 1024 RGB
 * image of hashed radiance (a squared uniform, scaled to [0, 16)) is
 * tone mapped several times with different exposures. Per channel: exposure
 * multiply, the Narkowicz ACES fit (a rational function, one division), a
 * clamp, then the sRGB transfer curve. pow() is replaced by Tardif's
 * sqrt-based polynomial fit (three IEEE-exact square roots), so every
 * language computes the same value; the linear toe below 0.0031308 is kept.
 * The result is rounded to u8 and stored in an output buffer.
 * Stresses: streaming f32 loads and u8 stores over 12 MB + 3 MB (memory
 * bandwidth plus compute), a division and three sqrts per channel, float
 * clamps and a float -> u8 conversion, a branch the optimiser may turn into
 * a select.
 * One line: the sum of all output bytes over all passes, then how many
 * output bytes were saturated at 255.
 * Equivalent to tonemap_srgb.{axle,c,rs}.
 *
 * Compile with:
 *   clang++ -O3 -std=c++17 -ffp-contract=off -fno-math-errno -o tonemap_srgb_cpp_o3 tonemap_srgb.cpp
 */

#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>

#define F(x) ((float)(x))

#define PIXELS 1048576
#define PASSES 60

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

static inline float aces(float x) {
    return (x * (F(2.51) * x + F(0.03))) / (x * (F(2.43) * x + F(0.59)) + F(0.14));
}

static inline float srgb_encode(float c) {
    if (c <= F(0.0031308)) {
        return c * F(12.92);
    }
    float s1 = sqrtf(c);
    float s2 = sqrtf(s1);
    float s3 = sqrtf(s2);
    return F(0.662002687) * s1 + F(0.684122060) * s2 - F(0.323583601) * s3 - F(0.0225411470) * c;
}

static inline uint8_t to_byte(float v) {
    float c = v < F(0.0) ? F(0.0) : (v > F(1.0) ? F(1.0) : v);
    return (uint8_t)(c * F(255.0) + F(0.5));
}

int main(void) {
    float *hdr = (float *)calloc((size_t)PIXELS * 3, sizeof(float));
    uint8_t *out = (uint8_t *)calloc((size_t)PIXELS * 3, 1);
    for (int32_t i = 0; i < PIXELS * 3; ++i) {
        float u = unit(hash32((uint32_t)i + 0x3c000000u));
        hdr[i] = u * u * F(16.0);
    }

    int64_t total = 0;
    int64_t saturated = 0;
    for (int32_t pass = 0; pass < PASSES; ++pass) {
        float exposure = F(0.25) + (float)pass * F(0.125);
        for (int32_t i = 0; i < PIXELS * 3; ++i) {
            float mapped = aces(hdr[i] * exposure);
            out[i] = to_byte(srgb_encode(mapped));
        }
        for (int32_t i = 0; i < PIXELS * 3; ++i) {
            total += (int64_t)out[i];
            if (out[i] == 255) {
                saturated += 1;
            }
        }
    }
    printf("%lld %lld\n", (long long)total, (long long)saturated);
    free(hdr);
    free(out);
    return 0;
}
