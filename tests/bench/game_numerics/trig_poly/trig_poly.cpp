/* sin / cos / atan2 from hand-written minimax polynomials, f32 throughout.
 * Cephes single-precision kernels (Cody-Waite reduction by pi/2 in three
 * pieces, degree-7 sine, degree-8 cosine, degree-9 arctangent). No libm call:
 * every language runs the same polynomial in the same f32 operation order.
 * Per iteration: an angle in [-1000, 1000) for sin and cos, a (y, x) pair for
 * atan2, all from an integer hash. Results are quantised (x 4096, truncated)
 * and summed in i64. One line: sin sum, cos sum, atan2 sum.
 * Equivalent to trig_poly.{axle,c,rs}.
 *
 * Compile with:
 *   clang++ -O3 -std=c++17 -ffp-contract=off -fno-math-errno -o trig_poly_cpp_o3 trig_poly.cpp
 */

#include <cstdint>
#include <cstdio>

#define F(x) ((float)(x))

static const float INV24 = F(5.9604644775390625e-8);

static const float TWO_OVER_PI = F(0.63661977236758134);
static const float PIO2_1 = F(1.5703125);
static const float PIO2_2 = F(4.837512969970703125e-4);
static const float PIO2_3 = F(7.54978995489188216e-8);

static const float SIN0 = F(-1.9515295891e-4);
static const float SIN1 = F(8.3321608736e-3);
static const float SIN2 = F(-1.6666654611e-1);
static const float COS0 = F(2.443315711809948e-5);
static const float COS1 = F(-1.388731625493765e-3);
static const float COS2 = F(4.166664568298827e-2);

static const float ATAN0 = F(8.05374449538e-2);
static const float ATAN1 = F(-1.38776856032e-1);
static const float ATAN2 = F(1.99777106478e-1);
static const float ATAN3 = F(-3.33329491539e-1);
static const float TAN_3PI_8 = F(2.414213562373095);
static const float TAN_PI_8 = F(0.4142135623730950);
static const float PIO2 = F(1.5707963267948966);
static const float PIO4 = F(0.7853981633974483);
static const float PI = F(3.141592653589793);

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

/* sin(r) and cos(r) of a reduced argument |r| <= pi/4. */
static inline float sin_kernel(float r) {
    float z = r * r;
    return (((SIN0 * z + SIN1) * z + SIN2) * z) * r + r;
}

static inline float cos_kernel(float r) {
    float z = r * r;
    return (((COS0 * z + COS1) * z + COS2) * z) * z - F(0.5) * z + F(1.0);
}

static inline float reduce(float x, int32_t n) {
    float fn_ = (float)n;
    return ((x - fn_ * PIO2_1) - fn_ * PIO2_2) - fn_ * PIO2_3;
}

static inline float sin_poly(float x) {
    int32_t n = ifloor(x * TWO_OVER_PI + F(0.5));
    float r = reduce(x, n);
    int32_t q = n & 3;
    if (q == 0) { return sin_kernel(r); }
    if (q == 1) { return cos_kernel(r); }
    if (q == 2) { return -sin_kernel(r); }
    return -cos_kernel(r);
}

static inline float cos_poly(float x) {
    int32_t n = ifloor(x * TWO_OVER_PI + F(0.5));
    float r = reduce(x, n);
    int32_t q = n & 3;
    if (q == 0) { return cos_kernel(r); }
    if (q == 1) { return -sin_kernel(r); }
    if (q == 2) { return -cos_kernel(r); }
    return sin_kernel(r);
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

int main(void) {
    const uint32_t N = 20000000u;
    int64_t sin_sum = 0;
    int64_t cos_sum = 0;
    int64_t atan_sum = 0;
    for (uint32_t i = 0; i < N; ++i) {
        uint32_t h = hash32(i * 3 + 1);
        float angle = (unit(h) * F(2.0) - F(1.0)) * F(1000.0);
        float y = unit(hash32(i * 3 + 2)) * F(2.0) - F(1.0);
        float x = unit(hash32(i * 3 + 3)) * F(2.0) - F(1.0);
        sin_sum += (int64_t)(sin_poly(angle) * F(4096.0));
        cos_sum += (int64_t)(cos_poly(angle) * F(4096.0));
        atan_sum += (int64_t)(atan2_poly(y, x) * F(4096.0));
    }
    printf("%lld %lld %lld\n", (long long)sin_sum, (long long)cos_sum, (long long)atan_sum);
    return 0;
}
