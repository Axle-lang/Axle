/* Interpolation of a sparse light signal with a validity test, as a renderer
 * that traces one pixel in sixteen and fills the rest does. A 1024 x 512
 * picture carries an i32 plane id and an f32 x 3 position per pixel (large flat
 * regions of 128 x 128 pixels, with about three thousand small 3 x 3 islands of
 * other ids), and a light sample (f32 x 3) at every 4th pixel each way. For
 * every other pixel the four surrounding samples are blended bilinearly,
 * restricted to those whose pixel has the same id and renormalised; if none has,
 * the heaviest sample whose id has the same low 3 bits and whose position is at
 * a similar distance from the eye (|da - db| <= 0.15 max(da, db) + 0.5, two
 * square roots) is taken; else the pixel gets zero. The result goes to an
 * f32 x 3 output. 128 passes, each with the eye moved a little.
 * The four sample corners and their weights travel as a 12-field struct passed
 * by value to the helper `shared_light`; the helper is not inlined by hand.
 * Stresses: gathered loads from three arrays, unpredictable branches (the
 * islands), a 12-field struct by value, short sqrt chains, a struct whose
 * arrays are reloaded across the loop.
 * One line: the sum of all outputs over all passes (x 256, truncated), then the
 * number of pixels taken by the blend, by the nearest compatible sample, and by
 * neither.
 * Equivalent to sparse_fill.{axle,cpp,rs}.
 *
 * Compile with:
 *   clang -O3 -ffp-contract=off -fno-math-errno -o sparse_fill_c_o3 sparse_fill.c
 */

#include <math.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

#define F(x) ((float)(x))

#define W 1024
#define H 512
#define S 4
#define GW 256
#define GH 128
#define PASSES 128

static const float INV24 = F(5.9604644775390625e-8);
static const float EPS = F(1.0e-4);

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

typedef struct {
    float x, y, z;
} V3;

/* The corners of the sample cell around a pixel: their pixels, their places in
 * the light grid and their bilinear weights. */
typedef struct {
    int64_t a, b, c, d;
    int64_t ga, gb, gc, gd;
    float wa, wb, wc, wd;
} Corners;

/* The light a pixel takes and which path gave it: 0 blend, 1 nearest compatible, 2 none. */
typedef struct {
    float x, y, z;
    int32_t path;
} Lit;

static int32_t clamp_idx(int32_t v, int32_t lo, int32_t hi) {
    if (v < lo) {
        return lo;
    }
    if (v > hi) {
        return hi;
    }
    return v;
}

/* True when two hit points lie at about the same distance from the eye. */
static bool similar(V3 a, V3 b, V3 eye) {
    float ax = a.x - eye.x;
    float ay = a.y - eye.y;
    float az = a.z - eye.z;
    float bx = b.x - eye.x;
    float by = b.y - eye.y;
    float bz = b.z - eye.z;
    float da = sqrtf(ax * ax + ay * ay + az * az);
    float db = sqrtf(bx * bx + by * by + bz * bz);
    float d = da - db;
    float ad = d < F(0.0) ? -d : d;
    float mx = da > db ? da : db;
    return ad <= F(0.15) * mx + F(0.5);
}

typedef struct {
    int32_t *sid;
    float *pos;
    float *light;
    float *out;
    int64_t n0, n1, n2;
} Frame;

/* True when the sample at pixel `at` faces `face` at about the distance of `pos`. */
static bool kin(const Frame *self, int64_t at, int32_t face, V3 pos, V3 eye) {
    int32_t s = self->sid[at];
    V3 q;
    q.x = self->pos[at * 3];
    q.y = self->pos[at * 3 + 1];
    q.z = self->pos[at * 3 + 2];
    return s >= 0 && (s & 7) == face && similar(q, pos, eye);
}

/* The light the four samples at `k` give a pixel on the plane `sid` at `pos`:
 * their bilinear blend over those on the same plane, else the heaviest of
 * those facing the same way at about the same distance, else nothing. */
static Lit shared_light(const Frame *self, Corners k, int32_t sid, V3 pos, V3 eye) {
    float sx = F(0.0);
    float sy = F(0.0);
    float sz = F(0.0);
    float weight = F(0.0);
    if (self->sid[k.a] == sid) {
        sx = sx + self->light[k.ga * 3] * k.wa;
        sy = sy + self->light[k.ga * 3 + 1] * k.wa;
        sz = sz + self->light[k.ga * 3 + 2] * k.wa;
        weight = weight + k.wa;
    }
    if (self->sid[k.b] == sid) {
        sx = sx + self->light[k.gb * 3] * k.wb;
        sy = sy + self->light[k.gb * 3 + 1] * k.wb;
        sz = sz + self->light[k.gb * 3 + 2] * k.wb;
        weight = weight + k.wb;
    }
    if (self->sid[k.c] == sid) {
        sx = sx + self->light[k.gc * 3] * k.wc;
        sy = sy + self->light[k.gc * 3 + 1] * k.wc;
        sz = sz + self->light[k.gc * 3 + 2] * k.wc;
        weight = weight + k.wc;
    }
    if (self->sid[k.d] == sid) {
        sx = sx + self->light[k.gd * 3] * k.wd;
        sy = sy + self->light[k.gd * 3 + 1] * k.wd;
        sz = sz + self->light[k.gd * 3 + 2] * k.wd;
        weight = weight + k.wd;
    }
    if (weight > EPS) {
        float inv = F(1.0) / weight;
        Lit r;
        r.x = sx * inv;
        r.y = sy * inv;
        r.z = sz * inv;
        r.path = 0;
        return r;
    }
    int32_t face = sid & 7;
    float best = F(0.0);
    int64_t from = -1;
    if (k.wa > best && kin(self, k.a, face, pos, eye)) {
        best = k.wa;
        from = k.ga;
    }
    if (k.wb > best && kin(self, k.b, face, pos, eye)) {
        best = k.wb;
        from = k.gb;
    }
    if (k.wc > best && kin(self, k.c, face, pos, eye)) {
        best = k.wc;
        from = k.gc;
    }
    if (k.wd > best && kin(self, k.d, face, pos, eye)) {
        best = k.wd;
        from = k.gd;
    }
    Lit r;
    if (from < 0) {
        r.x = F(0.0);
        r.y = F(0.0);
        r.z = F(0.0);
        r.path = 2;
        return r;
    }
    r.x = self->light[from * 3];
    r.y = self->light[from * 3 + 1];
    r.z = self->light[from * 3 + 2];
    r.path = 1;
    return r;
}

/* Fills every pixel that is not a sample from the samples around it. */
static void fill(Frame *self, V3 eye) {
    float inv_s = F(1.0) / (float)S;
    int64_t c0 = 0;
    int64_t c1 = 0;
    int64_t c2 = 0;
    for (int32_t y = 0; y < H; ++y) {
        int32_t gy0 = y / S;
        int32_t gy1 = clamp_idx(gy0 + 1, 0, GH - 1);
        float ty = (float)(y - gy0 * S) * inv_s;
        for (int32_t x = 0; x < W; ++x) {
            int32_t gx0 = x / S;
            if (gx0 * S == x && gy0 * S == y) {
                continue;
            }
            int32_t gx1 = clamp_idx(gx0 + 1, 0, GW - 1);
            float tx = (float)(x - gx0 * S) * inv_s;
            int64_t i = (int64_t)(y * W + x);
            Corners k;
            k.a = (int64_t)((gy0 * S) * W + gx0 * S);
            k.b = (int64_t)((gy0 * S) * W + gx1 * S);
            k.c = (int64_t)((gy1 * S) * W + gx0 * S);
            k.d = (int64_t)((gy1 * S) * W + gx1 * S);
            k.ga = (int64_t)(gy0 * GW + gx0);
            k.gb = (int64_t)(gy0 * GW + gx1);
            k.gc = (int64_t)(gy1 * GW + gx0);
            k.gd = (int64_t)(gy1 * GW + gx1);
            k.wa = (F(1.0) - tx) * (F(1.0) - ty);
            k.wb = tx * (F(1.0) - ty);
            k.wc = (F(1.0) - tx) * ty;
            k.wd = tx * ty;
            V3 p;
            p.x = self->pos[i * 3];
            p.y = self->pos[i * 3 + 1];
            p.z = self->pos[i * 3 + 2];
            Lit lit = shared_light(self, k, self->sid[i], p, eye);
            self->out[i * 3] = lit.x;
            self->out[i * 3 + 1] = lit.y;
            self->out[i * 3 + 2] = lit.z;
            if (lit.path == 0) {
                c0 = c0 + 1;
            } else if (lit.path == 1) {
                c1 = c1 + 1;
            } else {
                c2 = c2 + 1;
            }
        }
    }
    self->n0 = self->n0 + c0;
    self->n1 = self->n1 + c1;
    self->n2 = self->n2 + c2;
}

int main(void) {
    int32_t *sid = (int32_t *)calloc(524288, sizeof(int32_t));
    float *pos = (float *)calloc(1572864, sizeof(float));
    for (int32_t y = 0; y < H; ++y) {
        for (int32_t x = 0; x < W; ++x) {
            uint32_t rh = hash32((uint32_t)(x >> 7) * 7919u + (uint32_t)(y >> 7) * 104729u + 0x77u);
            int32_t id = (int32_t)((((rh >> 4) & 63u) * 8u) + (rh & 7u));
            uint32_t ch = hash32((uint32_t)(x >> 3) * 31337u + (uint32_t)(y >> 3) * 2713u + 0x99u);
            if ((ch & 7u) < 3u) {
                int32_t ox = (int32_t)((ch >> 3) % 6u);
                int32_t oy = (int32_t)((ch >> 8) % 6u);
                int32_t lx = x & 7;
                int32_t ly = y & 7;
                if (lx >= ox && lx < ox + 3 && ly >= oy && ly < oy + 3) {
                    uint32_t ih = hash32(ch + 0x1234u);
                    int32_t low = (int32_t)((ih >> 9) & 7u);
                    if (((ih >> 20) & 1u) == 0u) {
                        low = id & 7;
                    }
                    id = (int32_t)(((ih >> 12) & 63u) * 8u) + low;
                }
            }
            int32_t i = y * W + x;
            sid[i] = id;
            pos[i * 3] = (float)x * F(0.0625) + (float)((id * 37) & 15) * F(0.5);
            pos[i * 3 + 1] = (float)y * F(0.0625) + (float)((id * 53) & 15) * F(0.5);
            pos[i * 3 + 2] = F(4.0) + (float)((id >> 3) & 63) * F(0.5);
        }
    }
    float *light = (float *)calloc(98304, sizeof(float));
    for (int32_t i = 0; i < 98304; ++i) {
        light[i] = unit(hash32((uint32_t)i + 0x6d000000u)) * F(4.0);
    }
    float *out = (float *)calloc(1572864, sizeof(float));

    Frame *fr = (Frame *)calloc(1, sizeof(Frame));
    fr->sid = sid;
    fr->pos = pos;
    fr->light = light;
    fr->out = out;
    int64_t total = 0;
    for (int32_t pass = 0; pass < PASSES; ++pass) {
        float p = (float)pass;
        V3 eye;
        eye.x = F(20.0) + p * F(1.5);
        eye.y = F(10.0) - p * F(0.75);
        eye.z = F(-8.0) + p * F(0.5);
        fill(fr, eye);
        for (int32_t i = 0; i < 1572864; ++i) {
            total = total + (int64_t)(fr->out[i] * F(256.0));
        }
    }
    printf("%lld %lld %lld %lld\n", (long long)total, (long long)fr->n0, (long long)fr->n1, (long long)fr->n2);
    return 0;
}
