/* Voxel ray walk that skips empty space three ways. The world is 128^3 cells in
 * 8^3 sections of 16^3 (a heightfield of blocky hashed terrain plus a few
 * hashed floating cells, so most of the air above the ground is whole empty
 * sections). A u8 per section says empty or mixed. A u8 gap field, computed
 * once before the timed loop (not timed), holds for every cell the radius,
 * capped at 4, of the largest cube of empty cells centred on it.
 * The timed loop walks rays from hashed points in the air. At each cell: in an
 * empty section, leave the 16-box in one move; in a mixed section whose cell
 * has gap >= 2, leave the (2g+1)-cube in one move; otherwise take one
 * Amanatides-Woo step. Leaving a box recomputes the three exit times from the
 * box faces, takes the smallest, and re-derives the cell on the two other axes
 * by the floor of the point; the walk stops on a solid cell, on leaving the
 * world, or after GUARD iterations.
 * Stresses: data-dependent branches (three walking modes), u8 and u16 loads
 * (bounds checks in Axle), float -> int floors, a struct whose section fields
 * are written and reloaded across calls.
 * One line: rays that hit, the sum of the hit cell indices, the total number
 * of walk iterations.
 * Equivalent to gap_dda.{axle,c,rs}.
 *
 * Compile with:
 *   clang++ -O3 -std=c++17 -ffp-contract=off -fno-math-errno -o gap_dda_cpp_o3 gap_dda.cpp
 */

#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>

#define F(x) ((float)(x))

#define N_RAYS 4000000u
#define GUARD 512

static const float INV24 = F(5.9604644775390625e-8);
static const float NEVER = F(1.0e30);
static const float PARALLEL = F(1.0e-6);
static const float T_MAX = F(400.0);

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

/* The index of cell (x, y, z) in the section-major arrays: the section in the
 * high bits, the cell inside it in the low twelve. */
static int32_t cell_index(int32_t x, int32_t y, int32_t z) {
    int32_t sec = (((y >> 4) * 8 + (z >> 4)) * 8) + (x >> 4);
    return (sec << 12) | ((y & 15) << 8) | ((z & 15) << 4) | (x & 15);
}

/* The solid cells inside the box [x0, x1) x [y0, y1) x [z0, z1) from the prefix sums. */
static int32_t box_sum(const int32_t *pre, int32_t x0, int32_t y0, int32_t z0, int32_t x1,
                       int32_t y1, int32_t z1) {
    return pre[(y1 * 129 + z1) * 129 + x1] - pre[(y0 * 129 + z1) * 129 + x1] - pre[(y1 * 129 + z0) * 129 + x1]
         - pre[(y1 * 129 + z1) * 129 + x0] + pre[(y0 * 129 + z0) * 129 + x1] + pre[(y0 * 129 + z1) * 129 + x0]
         + pre[(y1 * 129 + z0) * 129 + x0] - pre[(y0 * 129 + z0) * 129 + x0];
}

typedef struct {
    uint8_t *classes;
    uint16_t *cache;
    uint8_t *gaps;
    int64_t steps;
    int32_t c_sec;
    int64_t c_base;
    int32_t c_cls;
} Walker;

/* Looks up the section of cell (cx, cy, cz): its number, the base of its cells and its class. */
static void resolve(Walker *self, int32_t cx, int32_t cy, int32_t cz) {
    int32_t sec = (((cy >> 4) * 8 + (cz >> 4)) * 8) + (cx >> 4);
    self->c_sec = sec;
    self->c_base = ((int64_t)sec << 12);
    self->c_cls = (int32_t)self->classes[sec];
}

/* Walks the ray from (ox, oy, oz) along (dx, dy, dz); the index of the solid
 * cell it enters, or -1. */
static int32_t walk(Walker *self, float ox, float oy, float oz, float dx, float dy, float dz) {
    int32_t cx = ifloor(ox);
    int32_t cy = ifloor(oy);
    int32_t cz = ifloor(oz);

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
        tmx = (float)(cx + 1) - ox;
        tmx = tmx * tdx;
    } else if (dx < -PARALLEL) {
        step_x = -1;
        tdx = F(-1.0) / dx;
        tmx = (ox - (float)cx) * tdx;
    }
    if (dy > PARALLEL) {
        tdy = F(1.0) / dy;
        tmy = (float)(cy + 1) - oy;
        tmy = tmy * tdy;
    } else if (dy < -PARALLEL) {
        step_y = -1;
        tdy = F(-1.0) / dy;
        tmy = (oy - (float)cy) * tdy;
    }
    if (dz > PARALLEL) {
        tdz = F(1.0) / dz;
        tmz = (float)(cz + 1) - oz;
        tmz = tmz * tdz;
    } else if (dz < -PARALLEL) {
        step_z = -1;
        tdz = F(-1.0) / dz;
        tmz = (oz - (float)cz) * tdz;
    }

    const uint16_t *cache = self->cache;
    const uint8_t *gaps = self->gaps;
    float t = F(0.0);
    int32_t axis = 1;
    resolve(self, cx, cy, cz);
    int32_t cls = self->c_cls;
    int64_t base = self->c_base;
    int32_t csx = cx >> 4;
    int32_t csy = cy >> 4;
    int32_t csz = cz >> 4;
    int32_t guard = 0;
    int32_t found = -1;
    while (guard < GUARD) {
        guard = guard + 1;

        int32_t box = 0;
        int32_t lx = 0;
        int32_t ly = 0;
        int32_t lz = 0;
        if (cls == 0) {
            box = 16;
            lx = cx & -16;
            ly = cy & -16;
            lz = cz & -16;
        } else {
            int32_t g = (int32_t)gaps[base + (int64_t)(((cy & 15) << 8) | ((cz & 15) << 4) | (cx & 15))];
            if (g >= 2) {
                box = 2 * g + 1;
                lx = cx - g;
                ly = cy - g;
                lz = cz - g;
            }
        }

        if (box > 0) {
            float ex = NEVER;
            float ey = NEVER;
            float ez = NEVER;
            if (dx > PARALLEL) {
                ex = (((float)(lx + box)) - ox) * tdx;
            } else if (dx < -PARALLEL) {
                ex = (ox - (float)lx) * tdx;
            }
            if (dy > PARALLEL) {
                ey = (((float)(ly + box)) - oy) * tdy;
            } else if (dy < -PARALLEL) {
                ey = (oy - (float)ly) * tdy;
            }
            if (dz > PARALLEL) {
                ez = (((float)(lz + box)) - oz) * tdz;
            } else if (dz < -PARALLEL) {
                ez = (oz - (float)lz) * tdz;
            }
            if (ex <= ey && ex <= ez) {
                t = ex;
                axis = 0;
            } else if (ey <= ez) {
                t = ey;
                axis = 1;
            } else {
                t = ez;
                axis = 2;
            }
            if (t > T_MAX) {
                break;
            }
            if (axis == 0) {
                if (step_x > 0) {
                    cx = lx + box;
                } else {
                    cx = lx - 1;
                }
            } else {
                cx = ifloor(ox + dx * t);
            }
            if (axis == 1) {
                if (step_y > 0) {
                    cy = ly + box;
                } else {
                    cy = ly - 1;
                }
            } else {
                cy = ifloor(oy + dy * t);
            }
            if (axis == 2) {
                if (step_z > 0) {
                    cz = lz + box;
                } else {
                    cz = lz - 1;
                }
            } else {
                cz = ifloor(oz + dz * t);
            }
            if (dx > PARALLEL) {
                tmx = (((float)(cx + 1)) - ox) * tdx;
            } else if (dx < -PARALLEL) {
                tmx = (ox - (float)cx) * tdx;
            }
            if (dy > PARALLEL) {
                tmy = (((float)(cy + 1)) - oy) * tdy;
            } else if (dy < -PARALLEL) {
                tmy = (oy - (float)cy) * tdy;
            }
            if (dz > PARALLEL) {
                tmz = (((float)(cz + 1)) - oz) * tdz;
            } else if (dz < -PARALLEL) {
                tmz = (oz - (float)cz) * tdz;
            }
        } else {
            if (tmx < tmy && tmx < tmz) {
                cx = cx + step_x;
                t = tmx;
                tmx = tmx + tdx;
                axis = 0;
            } else if (tmy < tmz) {
                cy = cy + step_y;
                t = tmy;
                tmy = tmy + tdy;
                axis = 1;
            } else {
                cz = cz + step_z;
                t = tmz;
                tmz = tmz + tdz;
                axis = 2;
            }
            if (t > T_MAX) {
                break;
            }
        }

        if (cx < 0 || cx >= 128 || cy < 0 || cy >= 128 || cz < 0 || cz >= 128) {
            break;
        }
        if ((cx >> 4) != csx || (cy >> 4) != csy || (cz >> 4) != csz) {
            csx = cx >> 4;
            csy = cy >> 4;
            csz = cz >> 4;
            resolve(self, cx, cy, cz);
            cls = self->c_cls;
            base = self->c_base;
        }

        int32_t s = (int32_t)cache[base + (int64_t)(((cy & 15) << 8) | ((cz & 15) << 4) | (cx & 15))];
        if (s != 0) {
            found = (cy * 128 + cz) * 128 + cx;
            break;
        }
    }
    (void)axis;
    self->steps = self->steps + (int64_t)guard;
    return found;
}

int main(void) {
    /* Terrain: blocky heights plus fine grain, 20 to 59 cells high. */
    int32_t *hm = (int32_t *)calloc(16384, sizeof(int32_t));
    for (int32_t z = 0; z < 128; ++z) {
        for (int32_t x = 0; x < 128; ++x) {
            uint32_t coarse = hash32((uint32_t)(x >> 3) * 1013u + (uint32_t)(z >> 3) * 7919u + 0x1234567u) % 36u;
            uint32_t fine = hash32((uint32_t)x * 65537u + (uint32_t)z + 0xabcu) % 5u;
            hm[z * 128 + x] = 20 + (int32_t)coarse + (int32_t)fine;
        }
    }
    uint16_t *cache = (uint16_t *)calloc(2097152, sizeof(uint16_t));
    uint8_t *classes = (uint8_t *)calloc(512, 1);
    for (int32_t y = 0; y < 128; ++y) {
        for (int32_t z = 0; z < 128; ++z) {
            for (int32_t x = 0; x < 128; ++x) {
                int32_t ci = cell_index(x, y, z);
                if (y < hm[z * 128 + x]) {
                    cache[ci] = (uint16_t)(1 + ((x + y + z) & 3));
                } else if (hash32((uint32_t)ci + 0x51ed270bu) % 65536u < 4u) {
                    cache[ci] = 9;
                }
                if (cache[ci] != 0) {
                    classes[ci >> 12] = 1;
                }
            }
        }
    }

    /* Prefix sums of the solid cells, then the gap field from them. */
    int32_t *pre = (int32_t *)calloc(2146689, sizeof(int32_t));
    for (int32_t y = 1; y < 129; ++y) {
        for (int32_t z = 1; z < 129; ++z) {
            for (int32_t x = 1; x < 129; ++x) {
                int32_t solid = 0;
                if (cache[cell_index(x - 1, y - 1, z - 1)] != 0) {
                    solid = 1;
                }
                pre[(y * 129 + z) * 129 + x] = solid + pre[((y - 1) * 129 + z) * 129 + x]
                    + pre[(y * 129 + (z - 1)) * 129 + x] + pre[(y * 129 + z) * 129 + (x - 1)]
                    - pre[((y - 1) * 129 + (z - 1)) * 129 + x] - pre[((y - 1) * 129 + z) * 129 + (x - 1)]
                    - pre[(y * 129 + (z - 1)) * 129 + (x - 1)] + pre[((y - 1) * 129 + (z - 1)) * 129 + (x - 1)];
            }
        }
    }
    uint8_t *gaps = (uint8_t *)calloc(2097152, 1);
    for (int32_t y = 0; y < 128; ++y) {
        for (int32_t z = 0; z < 128; ++z) {
            for (int32_t x = 0; x < 128; ++x) {
                int32_t ci = cell_index(x, y, z);
                if (cache[ci] == 0) {
                    int32_t g = 0;
                    int more = 1;
                    while (more && g < 4) {
                        int32_t n = g + 1;
                        if (x - n >= 0 && x + n <= 127 && y - n >= 0 && y + n <= 127 && z - n >= 0 && z + n <= 127
                            && box_sum(pre, x - n, y - n, z - n, x + n + 1, y + n + 1, z + n + 1) == 0) {
                            g = n;
                        } else {
                            more = 0;
                        }
                    }
                    gaps[ci] = (uint8_t)g;
                }
            }
        }
    }

    Walker *w = (Walker *)calloc(1, sizeof(Walker));
    w->classes = classes;
    w->cache = cache;
    w->gaps = gaps;
    int64_t hits = 0;
    int64_t idx_sum = 0;
    for (uint32_t r = 0; r < N_RAYS; ++r) {
        uint32_t b = r * 16u;
        int32_t x0 = (int32_t)(hash32(b + 1u) % 128u);
        int32_t z0 = (int32_t)(hash32(b + 2u) % 128u);
        int32_t y0 = 60 + (int32_t)(hash32(b + 3u) % 68u);
        while (y0 < 127 && w->cache[cell_index(x0, y0, z0)] != 0) {
            y0 = y0 + 1;
        }
        float ox = (float)x0 + unit(hash32(b + 4u));
        float oy = (float)y0 + unit(hash32(b + 5u));
        float oz = (float)z0 + unit(hash32(b + 6u));
        float dx = unit(hash32(b + 7u)) * F(2.0) - F(1.0);
        float dy = (unit(hash32(b + 8u)) * F(2.0) - F(1.0)) * F(0.6) - F(0.5);
        float dz = unit(hash32(b + 9u)) * F(2.0) - F(1.0);
        int32_t hit = walk(w, ox, oy, oz, dx, dy, dz);
        if (hit >= 0) {
            hits += 1;
            idx_sum += (int64_t)hit;
        }
    }
    printf("%lld %lld %lld\n", (long long)hits, (long long)idx_sum, (long long)w->steps);
    return 0;
}
