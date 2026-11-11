/* A hot function that returns a large record by value. `Hit` has 18 fields (a
 * flag, the distance, three cell coordinates, a face, a 3-float normal, four
 * ints, a float, an int and a 3-float vector: 72 bytes). `probe` shoots a ray
 * at an axis-aligned unit grid: three guarded reciprocals, the nearest of the
 * three plane crossings, and every field of the record filled from it. The
 * caller `plain` stores the whole record into the `last` slot of the tracer
 * (a field of long-lived state, as a worker does with the hit it just made)
 * and the loop then accumulates from four of its fields. Neither function is
 * marked inline or noinline. Each hashed ray is probed twice (the ray and its
 * coordinate-rotated twin), so `plain` has two call sites and a compiler cannot just
 * fold the one call into the loop.
 * Stresses: the aggregate return convention, the copy of a 72-byte record into
 * a field, store-to-load forwarding of the fields read back, a mutating
 * function on shared state (three cell stores and a counter per call).
 * One line: hits, sum of hit distances (x 256, truncated), sum of the x
 * coordinates of the hits, sum of their faces, sum of their colours.
 * Equivalent to hit_record.{axle,cpp,rs}.
 *
 * Compile with:
 *   clang -O3 -ffp-contract=off -fno-math-errno -o hit_record_c_o3 hit_record.c
 */

#include <math.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

#define F(x) ((float)(x))

#define N_RAYS 12000000u

static const float INV24 = F(5.9604644775390625e-8);
static const float NEVER = F(1.0e30);
static const float PARALLEL = F(1.0e-6);
static const float T_MAX = F(0.75);

static uint32_t hash32(uint32_t x) {
    uint32_t h = x;
    h = h ^ (h >> 16);
    h = h * 0x7feb352du;
    h = h ^ (h >> 15);
    h = h * 0x846ca68bu;
    h = h ^ (h >> 16);
    return h;
}

static float unit(uint32_t h) {
    return (float)(h >> 8) * INV24;
}

static int32_t ifloor(float v) {
    int32_t i = (int32_t)v;
    if ((float)i > v) {
        return i - 1;
    }
    return i;
}

typedef struct {
    float x, y, z;
} Vec3;

typedef struct {
    bool hit;
    float t;
    int32_t x, y, z;
    int32_t face;
    float nx, ny, nz;
    int32_t state;
    int32_t kind;
    int32_t color;
    int32_t fluid;
    float top;
    int32_t emit;
    Vec3 tr;
} Hit;

typedef struct {
    int32_t ax, ay, az;
    int32_t cx, cy, cz;
    int64_t calls;
    Hit last;
} Tracer;

/* The first plane crossing of the ray from (ox, oy, oz) along (dx, dy, dz)
 * through the unit grid anchored at (ax, ay, az), as a record. */
static Hit probe(Tracer *self, float ox, float oy, float oz, float dx, float dy, float dz) {
    int32_t ax = self->ax;
    int32_t ay = self->ay;
    int32_t az = self->az;
    int32_t cx = ax + ifloor(ox);
    int32_t cy = ay + ifloor(oy);
    int32_t cz = az + ifloor(oz);

    int32_t step_x = 1;
    int32_t step_y = 1;
    int32_t step_z = 1;
    float tdx = NEVER;
    float tdy = NEVER;
    float tdz = NEVER;
    float tmx = NEVER;
    float tmy = NEVER;
    float tmz = NEVER;
    if (dx > PARALLEL) {
        tdx = F(1.0) / dx;
        tmx = ((float)(cx + 1 - ax) - ox) * tdx;
    } else if (dx < -PARALLEL) {
        step_x = -1;
        tdx = F(-1.0) / dx;
        tmx = (ox - (float)(cx - ax)) * tdx;
    }
    if (dy > PARALLEL) {
        tdy = F(1.0) / dy;
        tmy = ((float)(cy + 1 - ay) - oy) * tdy;
    } else if (dy < -PARALLEL) {
        step_y = -1;
        tdy = F(-1.0) / dy;
        tmy = (oy - (float)(cy - ay)) * tdy;
    }
    if (dz > PARALLEL) {
        tdz = F(1.0) / dz;
        tmz = ((float)(cz + 1 - az) - oz) * tdz;
    } else if (dz < -PARALLEL) {
        step_z = -1;
        tdz = F(-1.0) / dz;
        tmz = (oz - (float)(cz - az)) * tdz;
    }

    float t = tmx;
    int32_t x = cx;
    int32_t y = cy;
    int32_t z = cz;
    int32_t face = 0;
    float nx = F(0.0);
    float ny = F(0.0);
    float nz = F(0.0);
    if (tmx <= tmy && tmx <= tmz) {
        x = cx + step_x;
        face = step_x > 0 ? 5 : 4;
        nx = step_x > 0 ? F(-1.0) : F(1.0);
    } else if (tmy <= tmz) {
        t = tmy;
        y = cy + step_y;
        face = step_y > 0 ? 0 : 1;
        ny = step_y > 0 ? F(-1.0) : F(1.0);
    } else {
        t = tmz;
        z = cz + step_z;
        face = step_z > 0 ? 3 : 2;
        nz = step_z > 0 ? F(-1.0) : F(1.0);
    }

    int32_t state = (x * 31 + y * 17 + z * 7) & 1023;
    int32_t kind = state & 7;
    self->cx = cx;
    self->cy = cy;
    self->cz = cz;
    self->calls = self->calls + 1;
    Hit res;
    res.hit = t <= T_MAX;
    res.t = t;
    res.x = x;
    res.y = y;
    res.z = z;
    res.face = face;
    res.nx = nx;
    res.ny = ny;
    res.nz = nz;
    res.state = state;
    res.kind = kind;
    res.color = state * 66051 + 255;
    res.fluid = (state >> 3) & 1;
    res.top = F(1.0) - t * F(0.125);
    res.emit = (state >> 6) & 15;
    res.tr.x = F(1.0) - t * F(0.05);
    res.tr.y = F(1.0) - t * F(0.1);
    res.tr.z = F(1.0) - t * F(0.2);
    return res;
}

/* Probes the ray, keeps the whole record in `last` and answers whether it hit. */
static bool plain(Tracer *self, float ox, float oy, float oz, float dx, float dy, float dz) {
    Hit res = probe(self, ox, oy, oz, dx, dy, dz);
    self->last = res;
    return res.hit;
}

int main(void) {
    Tracer *tr = (Tracer *)calloc(1, sizeof(Tracer));
    tr->ax = 3;
    tr->ay = -5;
    tr->az = 11;
    tr->last.face = 1;
    tr->last.ny = F(1.0);
    tr->last.top = F(1.0);
    tr->last.tr.x = F(1.0);
    tr->last.tr.y = F(1.0);
    tr->last.tr.z = F(1.0);

    int64_t hits = 0;
    int64_t sum_t = 0;
    int64_t sum_x = 0;
    int64_t sum_face = 0;
    int64_t sum_color = 0;
    for (uint32_t r = 0; r < N_RAYS; ++r) {
        uint32_t b = r * 8u;
        float ox = unit(hash32(b + 1u)) * F(64.0);
        float oy = unit(hash32(b + 2u)) * F(64.0);
        float oz = unit(hash32(b + 3u)) * F(64.0);
        float dx = unit(hash32(b + 4u)) * F(2.0) - F(1.0);
        float dy = unit(hash32(b + 5u)) * F(2.0) - F(1.0);
        float dz = unit(hash32(b + 6u)) * F(2.0) - F(1.0);
        if (plain(tr, ox, oy, oz, dx, dy, dz)) {
            hits += 1;
            sum_t += (int64_t)(tr->last.t * F(256.0));
            sum_x += (int64_t)tr->last.x;
            sum_face += (int64_t)tr->last.face;
            sum_color += (int64_t)tr->last.color;
        }
        if (plain(tr, oz, ox, oy, dz, dx, dy)) {
            hits += 1;
            sum_t += (int64_t)(tr->last.t * F(256.0));
            sum_x += (int64_t)tr->last.x;
            sum_face += (int64_t)tr->last.face;
            sum_color += (int64_t)tr->last.color;
        }
    }
    printf("%lld %lld %lld %lld %lld\n", (long long)hits, (long long)sum_t, (long long)sum_x,
           (long long)sum_face, (long long)sum_color);
    free(tr);
    return 0;
}
