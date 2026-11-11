/* Cook-Torrance GGX BRDF evaluated over many (N, V, L, roughness) samples:
 * GGX normal distribution, Smith-Schlick geometry, Schlick Fresnel, plus a
 * Lambert diffuse term, all f32. 4096 hashed unit-vector triples are built
 * once (rejection sampling the ball, then one sqrt and one division each);
 * the timed loop walks them again and again, pairing every triple with one of
 * sixteen roughness values. The half vector costs a sqrt and a division per
 * sample; the BRDF itself two more divisions, each guarded.
 * Stresses: dense f32 arithmetic with several divides, small-array loads
 * (bounds checks in Axle), early-out branches on facing tests.
 * One line: samples that faced the light, then the sum of the quantised
 * BRDF x cosine (x 256, clamped at 64 before quantising, truncated).
 * Equivalent to ggx_brdf.{axle,c,rs}.
 *
 * Compile with:
 *   clang++ -O3 -std=c++17 -ffp-contract=off -fno-math-errno -o ggx_brdf_cpp_o3 ggx_brdf.cpp
 */

#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>

#define F(x) ((float)(x))

#define SETS 4096
#define N_EVAL 250000000u

static const float INV24 = F(5.9604644775390625e-8);
static const float PI = F(3.141592653589793);
static const float F0 = F(0.04);
static const float EPS = F(1.0e-6);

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

typedef struct {
    float x;
    float y;
    float z;
} V3;

/* A hashed unit vector: the first of 16 rejection attempts that lands in the
 * ball, normalised; (0, 0, 1) if none does. */
static V3 unit_vector(uint32_t base) {
    for (uint32_t a = 0; a < 16u; ++a) {
        uint32_t k = base + a * 4u;
        float x = unit(hash32(k + 1u)) * F(2.0) - F(1.0);
        float y = unit(hash32(k + 2u)) * F(2.0) - F(1.0);
        float z = unit(hash32(k + 3u)) * F(2.0) - F(1.0);
        float r2 = x * x + y * y + z * z;
        if (r2 > F(1.0) || r2 < F(1.0e-4)) {
            continue;
        }
        float inv = F(1.0) / sqrtf(r2);
        V3 v;
        v.x = x * inv;
        v.y = y * inv;
        v.z = z * inv;
        return v;
    }
    V3 up = {F(0.0), F(0.0), F(1.0)};
    return up;
}

int main(void) {
    float *vecs = (float *)calloc((size_t)SETS * 9, sizeof(float));
    float *rough = (float *)calloc(16, sizeof(float));
    for (int32_t i = 0; i < SETS; ++i) {
        for (int32_t m = 0; m < 3; ++m) {
            V3 v = unit_vector((uint32_t)(i * 3 + m) * 64u);
            vecs[i * 9 + m * 3 + 0] = v.x;
            vecs[i * 9 + m * 3 + 1] = v.y;
            vecs[i * 9 + m * 3 + 2] = v.z;
        }
    }
    for (int32_t j = 0; j < 16; ++j) {
        rough[j] = F(0.04) + (float)j * F(0.06);
    }

    int64_t facing = 0;
    int64_t sum = 0;
    for (uint32_t i = 0; i < N_EVAL; ++i) {
        int32_t s = (int32_t)(i & (SETS - 1));
        float r = rough[(i >> 12) & 15u];
        float nx = vecs[s * 9 + 0];
        float ny = vecs[s * 9 + 1];
        float nz = vecs[s * 9 + 2];
        float vx = vecs[s * 9 + 3];
        float vy = vecs[s * 9 + 4];
        float vz = vecs[s * 9 + 5];
        float lx = vecs[s * 9 + 6];
        float ly = vecs[s * 9 + 7];
        float lz = vecs[s * 9 + 8];

        float ndl = nx * lx + ny * ly + nz * lz;
        float ndv = nx * vx + ny * vy + nz * vz;
        if (ndl <= F(0.0) || ndv <= F(0.0)) {
            continue;
        }
        float hx = vx + lx;
        float hy = vy + ly;
        float hz = vz + lz;
        float h2 = hx * hx + hy * hy + hz * hz;
        if (h2 < F(1.0e-12)) {
            continue;
        }
        float hinv = F(1.0) / sqrtf(h2);
        hx = hx * hinv;
        hy = hy * hinv;
        hz = hz * hinv;
        float ndh = nx * hx + ny * hy + nz * hz;
        float vdh = vx * hx + vy * hy + vz * hz;
        facing += 1;

        float a = r * r;
        float a2 = a * a;
        float dd = ndh * ndh * (a2 - F(1.0)) + F(1.0);
        float d = a2 / (PI * dd * dd);

        float kk = (r + F(1.0)) * (r + F(1.0)) / F(8.0);
        float g1l = ndl / (ndl * (F(1.0) - kk) + kk);
        float g1v = ndv / (ndv * (F(1.0) - kk) + kk);
        float g = g1l * g1v;

        float m = F(1.0) - vdh;
        float m2 = m * m;
        float fr = F0 + (F(1.0) - F0) * (m2 * m2 * m);

        float denom = F(4.0) * ndl * ndv;
        float spec = denom > EPS ? d * g * fr / denom : F(0.0);
        float diffuse = (F(1.0) - fr) * (F(1.0) / PI);
        float lo = (diffuse + spec) * ndl;
        float clamped = lo < F(64.0) ? lo : F(64.0);
        sum += (int64_t)(clamped * F(256.0));
    }
    printf("%lld %lld\n", (long long)facing, (long long)sum);
    free(vecs);
    free(rough);
    return 0;
}
