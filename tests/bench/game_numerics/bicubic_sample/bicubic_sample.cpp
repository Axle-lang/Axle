/* Bilinear and Catmull-Rom bicubic sampling of a 512 x 512 f32 image at
 * hashed coordinates that run four texels past every edge, so the clamp-to-edge
 * addressing is exercised on one sample in sixteen. The bicubic filter reads
 * a 4 x 4 neighbourhood: sixteen clamped, indexed loads per sample.
 * Stresses: array indexing with integer clamps (the bounds-check case: every
 * index is clamped, so a compiler that can prove it removes the checks),
 * f32 -> int floor, dependent multiply-add chains for the weights.
 * One line: sum of the quantised bicubic results (x 4096, truncated), of the
 * bilinear results, and how many bicubic results overshot 1.0.
 * Equivalent to bicubic_sample.{axle,c,rs}.
 *
 * Compile with:
 *   clang++ -O3 -std=c++17 -ffp-contract=off -fno-math-errno -o bicubic_sample_cpp_o3 bicubic_sample.cpp
 */

#include <cstdint>
#include <cstdio>
#include <cstdlib>

#define F(x) ((float)(x))

#define W 512
#define H 512
#define N_SAMPLES 60000000u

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

static inline int32_t ifloor(float x) {
    int32_t t = (int32_t)x;
    if ((float)t > x) {
        return t - 1;
    }
    return t;
}

static inline int32_t clampi(int32_t v, int32_t lo, int32_t hi) {
    if (v < lo) {
        return lo;
    }
    if (v > hi) {
        return hi;
    }
    return v;
}

static inline float texel(const float *img, int32_t x, int32_t y) {
    return img[clampi(y, 0, H - 1) * W + clampi(x, 0, W - 1)];
}

static inline float lerp(float a, float b, float t) {
    return a + (b - a) * t;
}

static inline float bilinear(const float *img, float u, float v) {
    int32_t x0 = ifloor(u);
    int32_t y0 = ifloor(v);
    float tx = u - (float)x0;
    float ty = v - (float)y0;
    float a = lerp(texel(img, x0, y0), texel(img, x0 + 1, y0), tx);
    float b = lerp(texel(img, x0, y0 + 1), texel(img, x0 + 1, y0 + 1), tx);
    return lerp(a, b, ty);
}

static inline float row4(const float *img, int32_t y, int32_t x0, float w0, float w1, float w2, float w3) {
    return w0 * texel(img, x0 - 1, y) + w1 * texel(img, x0, y) + w2 * texel(img, x0 + 1, y) +
           w3 * texel(img, x0 + 2, y);
}

static inline float bicubic(const float *img, float u, float v) {
    int32_t x0 = ifloor(u);
    int32_t y0 = ifloor(v);
    float tx = u - (float)x0;
    float ty = v - (float)y0;
    float xw0 = ((F(-0.5) * tx + F(1.0)) * tx - F(0.5)) * tx;
    float xw1 = (F(1.5) * tx - F(2.5)) * tx * tx + F(1.0);
    float xw2 = ((F(-1.5) * tx + F(2.0)) * tx + F(0.5)) * tx;
    float xw3 = (F(0.5) * tx - F(0.5)) * tx * tx;
    float yw0 = ((F(-0.5) * ty + F(1.0)) * ty - F(0.5)) * ty;
    float yw1 = (F(1.5) * ty - F(2.5)) * ty * ty + F(1.0);
    float yw2 = ((F(-1.5) * ty + F(2.0)) * ty + F(0.5)) * ty;
    float yw3 = (F(0.5) * ty - F(0.5)) * ty * ty;
    float r0 = row4(img, y0 - 1, x0, xw0, xw1, xw2, xw3);
    float r1 = row4(img, y0, x0, xw0, xw1, xw2, xw3);
    float r2 = row4(img, y0 + 1, x0, xw0, xw1, xw2, xw3);
    float r3 = row4(img, y0 + 2, x0, xw0, xw1, xw2, xw3);
    return yw0 * r0 + yw1 * r1 + yw2 * r2 + yw3 * r3;
}

int main(void) {
    float *img = (float *)calloc((size_t)W * H, sizeof(float));
    for (int32_t i = 0; i < W * H; ++i) {
        img[i] = unit(hash32((uint32_t)i));
    }

    int64_t cubic_sum = 0;
    int64_t linear_sum = 0;
    int64_t overshoot = 0;
    for (uint32_t i = 0; i < N_SAMPLES; ++i) {
        float u = unit(hash32(i * 2u + 0x51000000u)) * F(520.0) - F(4.0);
        float v = unit(hash32(i * 2u + 0x51000001u)) * F(520.0) - F(4.0);
        float c = bicubic(img, u, v);
        float l = bilinear(img, u, v);
        cubic_sum += (int64_t)(c * F(4096.0));
        linear_sum += (int64_t)(l * F(4096.0));
        if (c > F(1.0)) {
            overshoot += 1;
        }
    }
    printf("%lld %lld %lld\n", (long long)cubic_sum, (long long)linear_sum, (long long)overshoot);
    free(img);
    return 0;
}
