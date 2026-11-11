/* Order-2 spherical harmonics (9 coefficients x RGB): projection of an
 * analytic sky onto SH, then diffuse irradiance evaluation for many normals
 * (Ramamoorthi & Hanrahan). Directions come from rejection sampling the unit
 * ball with hashed coordinates and one sqrt and one division to normalise.
 * The 27 projection accumulators are f64 in a heap array; the basis lives in
 * a small f32 scratch array that is written and read back every sample.
 * Stresses: small-array loads and stores in the hot loop (bounds checks in
 * Axle), f32 -> f64 widening, a rejection loop with a data-dependent branch,
 * a sqrt and a division per direction.
 * One line: accepted projection samples, then the sums of the quantised
 * irradiance (x 1024, truncated, clamped at zero) for R, G and B.
 * Equivalent to sh9_irradiance.{axle,c,rs}.
 *
 * Compile with:
 *   clang++ -O3 -std=c++17 -ffp-contract=off -fno-math-errno -o sh9_irradiance_cpp_o3 sh9_irradiance.cpp
 */

#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>

#define F(x) ((float)(x))

#define N_PROJECT 7000000
#define N_EVAL 16000000
#define EVAL_SEED 0x10000000u

static const float INV24 = F(5.9604644775390625e-8);

static const float Y00 = F(0.282095);
static const float Y1 = F(0.488603);
static const float Y2A = F(1.092548);
static const float Y2B = F(0.315392);
static const float Y2C = F(0.546274);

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

static inline void sh_basis(float *b, float x, float y, float z) {
    b[0] = Y00;
    b[1] = Y1 * y;
    b[2] = Y1 * z;
    b[3] = Y1 * x;
    b[4] = Y2A * (x * y);
    b[5] = Y2A * (y * z);
    b[6] = Y2B * (F(3.0) * z * z - F(1.0));
    b[7] = Y2A * (x * z);
    b[8] = Y2C * (x * x - y * y);
}

typedef struct {
    float r;
    float g;
    float b;
} Rgb;

/* Radiance of the analytic sky seen along the unit vector (x, y, z). */
static inline Rgb sky(float x, float y, float z) {
    float t = F(0.5) * (y + F(1.0));
    float sd = x * F(0.48) + y * F(0.64) + z * F(0.6);
    float s = sd > F(0.0) ? sd : F(0.0);
    float s2 = s * s;
    float s4 = s2 * s2;
    float s8 = s4 * s4;
    Rgb c;
    c.r = (F(1.0) - t) * F(0.9) + t * F(0.25) + s8 * F(6.0);
    c.g = (F(1.0) - t) * F(0.8) + t * F(0.45) + s8 * F(5.0);
    c.b = (F(1.0) - t) * F(0.7) + t * F(0.85) + s8 * F(3.5);
    return c;
}

int main(void) {
    double *acc = (double *)calloc(27, sizeof(double));
    float *basis = (float *)calloc(9, sizeof(float));

    int64_t accepted = 0;
    uint32_t a = 0;
    while (accepted < N_PROJECT) {
        uint32_t k = a * 4u;
        a += 1;
        float x = unit(hash32(k + 1u)) * F(2.0) - F(1.0);
        float y = unit(hash32(k + 2u)) * F(2.0) - F(1.0);
        float z = unit(hash32(k + 3u)) * F(2.0) - F(1.0);
        float r2 = x * x + y * y + z * z;
        if (r2 > F(1.0) || r2 < F(1.0e-4)) {
            continue;
        }
        float inv = F(1.0) / sqrtf(r2);
        x = x * inv;
        y = y * inv;
        z = z * inv;
        accepted += 1;
        Rgb l = sky(x, y, z);
        sh_basis(basis, x, y, z);
        for (int32_t j = 0; j < 9; ++j) {
            acc[j * 3 + 0] += (double)(l.r * basis[j]);
            acc[j * 3 + 1] += (double)(l.g * basis[j]);
            acc[j * 3 + 2] += (double)(l.b * basis[j]);
        }
    }

    /* Fold in the 4 pi / N sphere weight and the cosine-lobe convolution. */
    double w = 12.566370614359172 / (double)N_PROJECT;
    float *coef = (float *)calloc(27, sizeof(float));
    for (int32_t j = 0; j < 9; ++j) {
        double band = j == 0 ? 3.141592653589793 : (j < 4 ? 2.0943951023931953 : 0.7853981633974483);
        for (int32_t c = 0; c < 3; ++c) {
            coef[j * 3 + c] = (float)(acc[j * 3 + c] * w * band);
        }
    }

    int64_t er = 0;
    int64_t eg = 0;
    int64_t eb = 0;
    uint32_t e = 0;
    int64_t done = 0;
    while (done < N_EVAL) {
        uint32_t k = e * 4u + EVAL_SEED;
        e += 1;
        float x = unit(hash32(k + 1u)) * F(2.0) - F(1.0);
        float y = unit(hash32(k + 2u)) * F(2.0) - F(1.0);
        float z = unit(hash32(k + 3u)) * F(2.0) - F(1.0);
        float r2 = x * x + y * y + z * z;
        if (r2 > F(1.0) || r2 < F(1.0e-4)) {
            continue;
        }
        float inv = F(1.0) / sqrtf(r2);
        x = x * inv;
        y = y * inv;
        z = z * inv;
        done += 1;
        sh_basis(basis, x, y, z);
        float sr = F(0.0);
        float sg = F(0.0);
        float sb = F(0.0);
        for (int32_t j = 0; j < 9; ++j) {
            sr += coef[j * 3 + 0] * basis[j];
            sg += coef[j * 3 + 1] * basis[j];
            sb += coef[j * 3 + 2] * basis[j];
        }
        sr = sr > F(0.0) ? sr : F(0.0);
        sg = sg > F(0.0) ? sg : F(0.0);
        sb = sb > F(0.0) ? sb : F(0.0);
        er += (int64_t)(sr * F(1024.0));
        eg += (int64_t)(sg * F(1024.0));
        eb += (int64_t)(sb * F(1024.0));
    }
    printf("%lld %lld %lld %lld\n", (long long)accepted, (long long)er, (long long)eg, (long long)eb);
    free(acc);
    free(basis);
    free(coef);
    return 0;
}
