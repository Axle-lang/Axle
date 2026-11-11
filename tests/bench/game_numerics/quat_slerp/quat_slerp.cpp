/* Quaternion slerp and nlerp chains with renormalisation, f32.
 * One chain folds a hashed unit quaternion into the running orientation with
 * slerp (shortest arc; the half-angle comes from a polynomial atan2 of
 * sqrt(1 - d^2) and d, sin() from a degree-13 Taylor polynomial, both written
 * out here; near-parallel pairs fall back to nlerp), a second chain does the
 * same with nlerp alone. Every renormalisation is a sqrt and a guarded
 * divide.
 * Stresses: a 16-byte struct passed and returned by value, sqrt and division
 * latency, a data-dependent branch between slerp and nlerp, polynomial
 * evaluation.
 * One line: sums of the quantised x, y, z components (x 1024, truncated) of
 * the slerp chain, then of the x component of the nlerp chain.
 * Equivalent to quat_slerp.{axle,c,rs}.
 *
 * Compile with:
 *   clang++ -O3 -std=c++17 -ffp-contract=off -fno-math-errno -o quat_slerp_cpp_o3 quat_slerp.cpp
 */

#include <cmath>
#include <cstdint>
#include <cstdio>

#define F(x) ((float)(x))

#define N_ITER 12000000u

static const float INV24 = F(5.9604644775390625e-8);

static const float S1 = F(-0.16666666666666666);
static const float S2 = F(0.008333333333333333);
static const float S3 = F(-1.984126984126984e-4);
static const float S4 = F(2.7557319223985893e-6);
static const float S5 = F(-2.505210838544172e-8);
static const float S6 = F(1.6059043836821613e-10);

static const float ATAN0 = F(8.05374449538e-2);
static const float ATAN1 = F(-1.38776856032e-1);
static const float ATAN2 = F(1.99777106478e-1);
static const float ATAN3 = F(-3.33329491539e-1);
static const float TAN_3PI_8 = F(2.414213562373095);
static const float TAN_PI_8 = F(0.4142135623730950);
static const float PIO2 = F(1.5707963267948966);
static const float PIO4 = F(0.7853981633974483);
static const float PI = F(3.141592653589793);

typedef struct {
    float x;
    float y;
    float z;
    float w;
} Quat;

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

static inline float sin_taylor(float x) {
    float z = x * x;
    return x * (F(1.0) + z * (S1 + z * (S2 + z * (S3 + z * (S4 + z * (S5 + z * S6))))));
}

static inline float atan_poly(float x) {
    int neg = x < F(0.0);
    float a = neg ? -x : x;
    float base = 0.0f;
    if (a > TAN_3PI_8) {
        base = PIO2;
        a = -(F(1.0) / a);
    } else if (a > TAN_PI_8) {
        base = PIO4;
        a = (a - F(1.0)) / (a + F(1.0));
    }
    float z = a * a;
    float p = ((((ATAN0 * z + ATAN1) * z + ATAN2) * z + ATAN3) * z) * a + a;
    float r = base + p;
    return neg ? -r : r;
}

static inline float atan2_poly(float y, float x) {
    if (x == F(0.0)) {
        if (y > F(0.0)) { return PIO2; }
        if (y < F(0.0)) { return -PIO2; }
        return 0.0f;
    }
    float a = atan_poly(y / x);
    if (x < F(0.0)) {
        if (y >= F(0.0)) { return a + PI; }
        return a - PI;
    }
    return a;
}

static inline Quat quat_new(float x, float y, float z, float w) {
    Quat q = {x, y, z, w};
    return q;
}

static inline float quat_dot(Quat a, Quat b) {
    return a.x * b.x + a.y * b.y + a.z * b.z + a.w * b.w;
}

static inline Quat quat_scale(Quat a, float s) {
    return quat_new(a.x * s, a.y * s, a.z * s, a.w * s);
}

static inline Quat quat_add(Quat a, Quat b) {
    return quat_new(a.x + b.x, a.y + b.y, a.z + b.z, a.w + b.w);
}

static inline Quat quat_normalize(Quat a) {
    float len2 = quat_dot(a, a);
    if (len2 < F(1.0e-12)) {
        return quat_new(F(0.0), F(0.0), F(0.0), F(1.0));
    }
    float inv = F(1.0) / sqrtf(len2);
    return quat_scale(a, inv);
}

static inline Quat quat_nlerp(Quat a, Quat b, float t) {
    float d = quat_dot(a, b);
    Quat bb = d < F(0.0) ? quat_scale(b, F(-1.0)) : b;
    return quat_normalize(quat_add(quat_scale(a, F(1.0) - t), quat_scale(bb, t)));
}

static inline Quat quat_slerp(Quat a, Quat b, float t) {
    float d = quat_dot(a, b);
    Quat bb = b;
    if (d < F(0.0)) {
        bb = quat_scale(b, F(-1.0));
        d = -d;
    }
    if (d > F(0.9995)) {
        return quat_nlerp(a, bb, t);
    }
    float s2 = F(1.0) - d * d;
    float sn = s2 > F(0.0) ? sqrtf(s2) : F(0.0);
    float theta = atan2_poly(sn, d);
    float s = sin_taylor(theta);
    if (s < F(1.0e-6)) {
        return quat_nlerp(a, bb, t);
    }
    float inv = F(1.0) / s;
    float w1 = sin_taylor((F(1.0) - t) * theta) * inv;
    float w2 = sin_taylor(t * theta) * inv;
    return quat_normalize(quat_add(quat_scale(a, w1), quat_scale(bb, w2)));
}

int main(void) {
    Quat qs = quat_new(F(0.0), F(0.0), F(0.0), F(1.0));
    Quat qn = quat_new(F(0.0), F(0.0), F(0.0), F(1.0));
    int64_t sx = 0;
    int64_t sy = 0;
    int64_t sz = 0;
    int64_t nx = 0;
    for (uint32_t i = 0; i < N_ITER; ++i) {
        uint32_t b = i * 8u;
        Quat r = quat_normalize(quat_new(unit(hash32(b + 1u)) * F(2.0) - F(1.0),
                                         unit(hash32(b + 2u)) * F(2.0) - F(1.0),
                                         unit(hash32(b + 3u)) * F(2.0) - F(1.0),
                                         unit(hash32(b + 4u)) * F(2.0) - F(1.0)));
        float t = unit(hash32(b + 5u));
        qs = quat_slerp(qs, r, t);
        qn = quat_nlerp(qn, r, t);
        sx += (int64_t)(qs.x * F(1024.0));
        sy += (int64_t)(qs.y * F(1024.0));
        sz += (int64_t)(qs.z * F(1024.0));
        nx += (int64_t)(qn.x * F(1024.0));
    }
    printf("%lld %lld %lld %lld\n", (long long)sx, (long long)sy, (long long)sz, (long long)nx);
    return 0;
}
