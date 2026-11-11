/* A particle integrator with sphere-sphere collisions found through a uniform
 * grid. 20000 equal spheres of radius 0.5 fall inside a 32^3 box with
 * bouncing walls. Each step: semi-implicit Euler (velocity first, then
 * position), wall clamps with restitution, a counting-sort rebuild of the
 * 32^3 cell grid (clear, count, prefix sum, scatter), then a pass over every
 * particle's 3 x 3 x 3 cell neighbourhood that resolves each overlapping pair
 * once (j > i) with a positional push and an impulse along the contact normal.
 * Positions and velocities are flat f32 arrays (x, y, z interleaved).
 * Stresses: integer array churn (counting sort), gather loads through the
 * sorted index list, a sqrt and a division per contact, store-to-load chains
 * on particles that touch several neighbours, branchy neighbour loops.
 * One line: contact count, then the sums of the quantised final positions
 * (x 256, truncated) for x, y, z, then the quantised kinetic energy (x 64).
 * Equivalent to particles_grid.{axle,c,rs}.
 *
 * Compile with:
 *   clang++ -O3 -std=c++17 -ffp-contract=off -fno-math-errno -o particles_grid_cpp_o3 particles_grid.cpp
 */

#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>

#define F(x) ((float)(x))

#define N 20000
#define STEPS 150
#define GRID 32
#define CELLS 32768

static const float INV24 = F(5.9604644775390625e-8);
static const float RADIUS = F(0.5);
static const float DIAM = F(1.0);
static const float DIAM2 = F(1.0);
static const float BOX = F(32.0);
static const float DT = F(0.008333333333333333);
static const float GRAV = F(9.8);
static const float WALL_E = F(0.6);
static const float PAIR_E = F(0.5);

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

static inline int32_t clampi(int32_t v, int32_t lo, int32_t hi) {
    if (v < lo) {
        return lo;
    }
    if (v > hi) {
        return hi;
    }
    return v;
}

int main(void) {
    float *pos = (float *)calloc((size_t)N * 3, sizeof(float));
    float *vel = (float *)calloc((size_t)N * 3, sizeof(float));
    int32_t *cell_of = (int32_t *)calloc(N, sizeof(int32_t));
    int32_t *start = (int32_t *)calloc(CELLS + 1, sizeof(int32_t));
    int32_t *cursor = (int32_t *)calloc(CELLS, sizeof(int32_t));
    int32_t *items = (int32_t *)calloc(N, sizeof(int32_t));

    for (int32_t i = 0; i < N; ++i) {
        for (int32_t k = 0; k < 3; ++k) {
            uint32_t h = (uint32_t)(i * 6 + k);
            pos[i * 3 + k] = RADIUS + unit(hash32(h)) * (BOX - DIAM);
            vel[i * 3 + k] = (unit(hash32(h + 3u)) * F(2.0) - F(1.0)) * F(3.0);
        }
    }

    int64_t contacts = 0;
    for (int32_t step = 0; step < STEPS; ++step) {
        /* Semi-implicit Euler and wall bounces. */
        for (int32_t i = 0; i < N; ++i) {
            vel[i * 3 + 1] = vel[i * 3 + 1] - GRAV * DT;
            for (int32_t k = 0; k < 3; ++k) {
                int32_t a = i * 3 + k;
                pos[a] = pos[a] + vel[a] * DT;
                if (pos[a] < RADIUS) {
                    pos[a] = RADIUS;
                    vel[a] = -vel[a] * WALL_E;
                } else if (pos[a] > BOX - RADIUS) {
                    pos[a] = BOX - RADIUS;
                    vel[a] = -vel[a] * WALL_E;
                }
            }
        }

        /* Counting sort of the particles into the cell grid. */
        for (int32_t c = 0; c <= CELLS; ++c) {
            start[c] = 0;
        }
        for (int32_t i = 0; i < N; ++i) {
            int32_t cx = clampi((int32_t)pos[i * 3 + 0], 0, GRID - 1);
            int32_t cy = clampi((int32_t)pos[i * 3 + 1], 0, GRID - 1);
            int32_t cz = clampi((int32_t)pos[i * 3 + 2], 0, GRID - 1);
            int32_t c = (cz << 10) | (cy << 5) | cx;
            cell_of[i] = c;
            start[c + 1] += 1;
        }
        for (int32_t c = 0; c < CELLS; ++c) {
            start[c + 1] += start[c];
            cursor[c] = start[c];
        }
        for (int32_t i = 0; i < N; ++i) {
            int32_t c = cell_of[i];
            items[cursor[c]] = i;
            cursor[c] += 1;
        }

        /* Pair resolution over the 3 x 3 x 3 neighbourhood. */
        for (int32_t i = 0; i < N; ++i) {
            int32_t c = cell_of[i];
            int32_t cz = c >> 10;
            int32_t cy = (c >> 5) & 31;
            int32_t cx = c & 31;
            for (int32_t oz = -1; oz <= 1; ++oz) {
                int32_t nz = cz + oz;
                if (nz < 0 || nz >= GRID) {
                    continue;
                }
                for (int32_t oy = -1; oy <= 1; ++oy) {
                    int32_t ny = cy + oy;
                    if (ny < 0 || ny >= GRID) {
                        continue;
                    }
                    for (int32_t ox = -1; ox <= 1; ++ox) {
                        int32_t nx = cx + ox;
                        if (nx < 0 || nx >= GRID) {
                            continue;
                        }
                        int32_t nc = (nz << 10) | (ny << 5) | nx;
                        for (int32_t s = start[nc]; s < start[nc + 1]; ++s) {
                            int32_t j = items[s];
                            if (j <= i) {
                                continue;
                            }
                            float dx = pos[j * 3 + 0] - pos[i * 3 + 0];
                            float dy = pos[j * 3 + 1] - pos[i * 3 + 1];
                            float dz = pos[j * 3 + 2] - pos[i * 3 + 2];
                            float d2 = dx * dx + dy * dy + dz * dz;
                            if (d2 >= DIAM2 || d2 < F(1.0e-12)) {
                                continue;
                            }
                            float dist = sqrtf(d2);
                            float inv = F(1.0) / dist;
                            float ux = dx * inv;
                            float uy = dy * inv;
                            float uz = dz * inv;
                            float push = (DIAM - dist) * F(0.5);
                            pos[i * 3 + 0] -= ux * push;
                            pos[i * 3 + 1] -= uy * push;
                            pos[i * 3 + 2] -= uz * push;
                            pos[j * 3 + 0] += ux * push;
                            pos[j * 3 + 1] += uy * push;
                            pos[j * 3 + 2] += uz * push;
                            float vn = (vel[j * 3 + 0] - vel[i * 3 + 0]) * ux +
                                       (vel[j * 3 + 1] - vel[i * 3 + 1]) * uy +
                                       (vel[j * 3 + 2] - vel[i * 3 + 2]) * uz;
                            if (vn < F(0.0)) {
                                float imp = -(F(1.0) + PAIR_E) * vn * F(0.5);
                                vel[i * 3 + 0] -= imp * ux;
                                vel[i * 3 + 1] -= imp * uy;
                                vel[i * 3 + 2] -= imp * uz;
                                vel[j * 3 + 0] += imp * ux;
                                vel[j * 3 + 1] += imp * uy;
                                vel[j * 3 + 2] += imp * uz;
                            }
                            contacts += 1;
                        }
                    }
                }
            }
        }
    }

    int64_t sx = 0;
    int64_t sy = 0;
    int64_t sz = 0;
    float energy = F(0.0);
    for (int32_t i = 0; i < N; ++i) {
        sx += (int64_t)(pos[i * 3 + 0] * F(256.0));
        sy += (int64_t)(pos[i * 3 + 1] * F(256.0));
        sz += (int64_t)(pos[i * 3 + 2] * F(256.0));
        energy += vel[i * 3 + 0] * vel[i * 3 + 0] + vel[i * 3 + 1] * vel[i * 3 + 1] +
                  vel[i * 3 + 2] * vel[i * 3 + 2];
    }
    printf("%lld %lld %lld %lld %lld\n", (long long)contacts, (long long)sx, (long long)sy, (long long)sz,
           (long long)(energy * F(64.0)));
    free(pos);
    free(vel);
    free(cell_of);
    free(start);
    free(cursor);
    free(items);
    return 0;
}
