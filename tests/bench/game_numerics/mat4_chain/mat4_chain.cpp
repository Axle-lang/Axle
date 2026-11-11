/* 4x4 matrix multiply chains and point transforms, f32, structs passed and
 * returned by value. The matrix is sixteen scalar fields (row-major,
 * m<row><col>), the product a plain sum of four products per cell in a fixed
 * order. Each iteration builds two rotations (cos / sin from the rational
 * parameterisation c = (1-t^2)/(1+t^2), s = 2t/(1+t^2); the divisor is never
 * below one) and a small translation, folds them into the running matrix
 * M = M * Rx * Ry * T, then transforms a hashed point by M.
 * Stresses: 64-byte struct passing and returning, long dependent f32
 * multiply-add chains, a float division per rotation.
 * One line: sum of the transformed points' components (x 1024, truncated)
 * for x, y and z, then the final matrix trace (x 1024, truncated).
 * Equivalent to mat4_chain.{axle,c,rs}.
 *
 * Compile with:
 *   clang++ -O3 -std=c++17 -ffp-contract=off -fno-math-errno -o mat4_chain_cpp_o3 mat4_chain.cpp
 */

#include <cstdint>
#include <cstdio>

#define F(x) ((float)(x))

#define N_ITER 24000000u

static const float INV24 = F(5.9604644775390625e-8);

typedef struct {
    float x;
    float y;
    float z;
} V3;

typedef struct {
    float m00;
    float m01;
    float m02;
    float m03;
    float m10;
    float m11;
    float m12;
    float m13;
    float m20;
    float m21;
    float m22;
    float m23;
    float m30;
    float m31;
    float m32;
    float m33;
} M4;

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

static inline M4 m4_mul(M4 a, M4 b) {
    M4 r = {
        a.m00 * b.m00 + a.m01 * b.m10 + a.m02 * b.m20 + a.m03 * b.m30,
        a.m00 * b.m01 + a.m01 * b.m11 + a.m02 * b.m21 + a.m03 * b.m31,
        a.m00 * b.m02 + a.m01 * b.m12 + a.m02 * b.m22 + a.m03 * b.m32,
        a.m00 * b.m03 + a.m01 * b.m13 + a.m02 * b.m23 + a.m03 * b.m33,
        a.m10 * b.m00 + a.m11 * b.m10 + a.m12 * b.m20 + a.m13 * b.m30,
        a.m10 * b.m01 + a.m11 * b.m11 + a.m12 * b.m21 + a.m13 * b.m31,
        a.m10 * b.m02 + a.m11 * b.m12 + a.m12 * b.m22 + a.m13 * b.m32,
        a.m10 * b.m03 + a.m11 * b.m13 + a.m12 * b.m23 + a.m13 * b.m33,
        a.m20 * b.m00 + a.m21 * b.m10 + a.m22 * b.m20 + a.m23 * b.m30,
        a.m20 * b.m01 + a.m21 * b.m11 + a.m22 * b.m21 + a.m23 * b.m31,
        a.m20 * b.m02 + a.m21 * b.m12 + a.m22 * b.m22 + a.m23 * b.m32,
        a.m20 * b.m03 + a.m21 * b.m13 + a.m22 * b.m23 + a.m23 * b.m33,
        a.m30 * b.m00 + a.m31 * b.m10 + a.m32 * b.m20 + a.m33 * b.m30,
        a.m30 * b.m01 + a.m31 * b.m11 + a.m32 * b.m21 + a.m33 * b.m31,
        a.m30 * b.m02 + a.m31 * b.m12 + a.m32 * b.m22 + a.m33 * b.m32,
        a.m30 * b.m03 + a.m31 * b.m13 + a.m32 * b.m23 + a.m33 * b.m33
    };
    return r;
}

static inline M4 m4_identity(void) {
    M4 r = {F(1.0), F(0.0), F(0.0), F(0.0),
            F(0.0), F(1.0), F(0.0), F(0.0),
            F(0.0), F(0.0), F(1.0), F(0.0),
            F(0.0), F(0.0), F(0.0), F(1.0)};
    return r;
}

static inline M4 m4_rot_x(float c, float s) {
    M4 r = {F(1.0), F(0.0), F(0.0), F(0.0),
            F(0.0), c, -s, F(0.0),
            F(0.0), s, c, F(0.0),
            F(0.0), F(0.0), F(0.0), F(1.0)};
    return r;
}

static inline M4 m4_rot_y(float c, float s) {
    M4 r = {c, F(0.0), s, F(0.0),
            F(0.0), F(1.0), F(0.0), F(0.0),
            -s, F(0.0), c, F(0.0),
            F(0.0), F(0.0), F(0.0), F(1.0)};
    return r;
}

static inline M4 m4_translate(float x, float y, float z) {
    M4 r = {F(1.0), F(0.0), F(0.0), x,
            F(0.0), F(1.0), F(0.0), y,
            F(0.0), F(0.0), F(1.0), z,
            F(0.0), F(0.0), F(0.0), F(1.0)};
    return r;
}

static inline V3 m4_point(M4 m, V3 v) {
    V3 r;
    r.x = m.m00 * v.x + m.m01 * v.y + m.m02 * v.z + m.m03;
    r.y = m.m10 * v.x + m.m11 * v.y + m.m12 * v.z + m.m13;
    r.z = m.m20 * v.x + m.m21 * v.y + m.m22 * v.z + m.m23;
    return r;
}

int main(void) {
    M4 m = m4_identity();
    int64_t sx = 0;
    int64_t sy = 0;
    int64_t sz = 0;
    for (uint32_t i = 0; i < N_ITER; ++i) {
        uint32_t b = i * 8u;
        float t1 = unit(hash32(b + 1u)) * F(2.0) - F(1.0);
        float t2 = unit(hash32(b + 2u)) * F(2.0) - F(1.0);
        float i1 = F(1.0) / (F(1.0) + t1 * t1);
        float i2 = F(1.0) / (F(1.0) + t2 * t2);
        M4 rx = m4_rot_x((F(1.0) - t1 * t1) * i1, F(2.0) * t1 * i1);
        M4 ry = m4_rot_y((F(1.0) - t2 * t2) * i2, F(2.0) * t2 * i2);
        M4 tr = m4_translate((unit(hash32(b + 3u)) - F(0.5)) * F(0.02),
                             (unit(hash32(b + 4u)) - F(0.5)) * F(0.02),
                             (unit(hash32(b + 5u)) - F(0.5)) * F(0.02));
        m = m4_mul(m4_mul(m4_mul(m, rx), ry), tr);
        V3 p;
        p.x = unit(hash32(b + 6u)) * F(2.0) - F(1.0);
        p.y = unit(hash32(b + 7u)) * F(2.0) - F(1.0);
        p.z = unit(hash32(b + 8u)) * F(2.0) - F(1.0);
        V3 q = m4_point(m, p);
        sx += (int64_t)(q.x * F(1024.0));
        sy += (int64_t)(q.y * F(1024.0));
        sz += (int64_t)(q.z * F(1024.0));
    }
    float trace = m.m00 + m.m11 + m.m22 + m.m33;
    printf("%lld %lld %lld %lld\n", (long long)sx, (long long)sy, (long long)sz,
           (long long)(trace * F(1024.0)));
    return 0;
}
