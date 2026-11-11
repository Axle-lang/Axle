/* Voxel DDA ray march (Amanatides & Woo) through a 64^3 grid of u8 cells.
 * The grid is filled from an integer hash (about 4% solid cells). Each ray
 * has a hashed origin inside the grid and a hashed unit direction; the march
 * steps cell by cell along the axis with the smallest tMax, stops on a solid
 * cell, on leaving the grid, or after MAX_STEPS. A direction component of
 * exactly zero uses a huge reciprocal instead of dividing by zero.
 * Stresses: an indexed u8 load per step (bounds check in Axle), a three-way
 * float compare ladder, integer cell stepping, one sqrt and a few divisions
 * per ray.
 * One line: hits, sum of hit distances (x 256, truncated), total steps.
 * Equivalent to voxel_dda.{axle,c,rs}.
 *
 * Compile with:
 *   clang++ -O3 -std=c++17 -ffp-contract=off -fno-math-errno -o voxel_dda_cpp_o3 voxel_dda.cpp
 */

#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>

#define F(x) ((float)(x))

#define G 64
#define MAX_STEPS 192
#define N_RAYS 6000000u

static const float INV24 = F(5.9604644775390625e-8);
static const float BIG = F(1.0e30);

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

int main(void) {
    uint8_t *grid = (uint8_t *)calloc((size_t)G * G * G, 1);
    for (int32_t i = 0; i < G * G * G; ++i) {
        uint32_t h = hash32((uint32_t)i + 0x9e3779b9u);
        if (h % 100u < 4u) {
            grid[i] = 1;
        }
    }

    int64_t hits = 0;
    int64_t dist_sum = 0;
    int64_t steps_total = 0;
    for (uint32_t r = 0; r < N_RAYS; ++r) {
        uint32_t b = r * 8u;
        float ox = unit(hash32(b + 1u)) * F(64.0);
        float oy = unit(hash32(b + 2u)) * F(64.0);
        float oz = unit(hash32(b + 3u)) * F(64.0);
        float dx = unit(hash32(b + 4u)) * F(2.0) - F(1.0);
        float dy = unit(hash32(b + 5u)) * F(2.0) - F(1.0);
        float dz = unit(hash32(b + 6u)) * F(2.0) - F(1.0);
        float len2 = dx * dx + dy * dy + dz * dz;
        if (len2 < F(1.0e-6)) {
            dx = F(1.0);
            dy = F(0.0);
            dz = F(0.0);
        } else {
            float inv = F(1.0) / sqrtf(len2);
            dx = dx * inv;
            dy = dy * inv;
            dz = dz * inv;
        }

        int32_t ix = (int32_t)ox;
        int32_t iy = (int32_t)oy;
        int32_t iz = (int32_t)oz;
        int32_t sx = dx > F(0.0) ? 1 : -1;
        int32_t sy = dy > F(0.0) ? 1 : -1;
        int32_t sz = dz > F(0.0) ? 1 : -1;
        float rx = dx == F(0.0) ? BIG : F(1.0) / dx;
        float ry = dy == F(0.0) ? BIG : F(1.0) / dy;
        float rz = dz == F(0.0) ? BIG : F(1.0) / dz;
        float tdx = rx < F(0.0) ? -rx : rx;
        float tdy = ry < F(0.0) ? -ry : ry;
        float tdz = rz < F(0.0) ? -rz : rz;
        int32_t nx = sx > 0 ? ix + 1 : ix;
        int32_t ny = sy > 0 ? iy + 1 : iy;
        int32_t nz = sz > 0 ? iz + 1 : iz;
        float tmx = dx == F(0.0) ? BIG : ((float)nx - ox) * rx;
        float tmy = dy == F(0.0) ? BIG : ((float)ny - oy) * ry;
        float tmz = dz == F(0.0) ? BIG : ((float)nz - oz) * rz;

        float t = F(0.0);
        int hit = 0;
        for (int32_t s = 0; s < MAX_STEPS; ++s) {
            steps_total += 1;
            if (grid[(iz * G + iy) * G + ix] != 0) {
                hit = 1;
                break;
            }
            if (tmx < tmy) {
                if (tmx < tmz) {
                    ix += sx;
                    t = tmx;
                    tmx += tdx;
                } else {
                    iz += sz;
                    t = tmz;
                    tmz += tdz;
                }
            } else {
                if (tmy < tmz) {
                    iy += sy;
                    t = tmy;
                    tmy += tdy;
                } else {
                    iz += sz;
                    t = tmz;
                    tmz += tdz;
                }
            }
            if (ix < 0 || ix >= G || iy < 0 || iy >= G || iz < 0 || iz >= G) {
                break;
            }
        }
        if (hit) {
            hits += 1;
            dist_sum += (int64_t)(t * F(256.0));
        }
    }
    printf("%lld %lld %lld\n", (long long)hits, (long long)dist_sum, (long long)steps_total);
    free(grid);
    return 0;
}
