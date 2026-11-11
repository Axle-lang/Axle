/* Screen-space light-shaft march over a prefiltered sky mask. A 1280 x 720 i32
 * id picture is built from the hash (blocks of 16 x 16 pixels that are mostly
 * "sky" or mostly something else, with a pixel of noise in sixteen), the share
 * of sky in every 8 x 8 block is computed once (a 160 x 90 f32 picture), and
 * then for every block a 24-step march toward a moving "sun" pixel reads that
 * share picture bilinearly. Each step is weighted by a smooth window that falls
 * to zero at the picture border and by a weight that decays geometrically
 * along the march; the result is the weighted share of sky seen, divided by
 * the larger of the weight seen and a floor, attenuated with the distance to
 * the sun. The march is repeated for 400 sun positions, some outside the
 * picture.
 * Stresses: bilinear reads with clamps (four loads per step, index clamping),
 * float -> int conversions, a branch on the window, a small inner loop with a
 * carried product (the decaying weight) and carried positions, a sqrt and two
 * divisions per march.
 * One line: the sum over the share picture (x 2^20, truncated), then the sum
 * over all marches (x 2^16, truncated).
 * Equivalent to shaft_march.{axle,c,rs}.
 *
 * Compile with:
 *   clang++ -O3 -std=c++17 -ffp-contract=off -fno-math-errno -o shaft_march_cpp_o3 shaft_march.cpp
 */

#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>

#define F(x) ((float)(x))

#define W 1280
#define H 720
#define STEP 8
#define GW 160
#define GH 90
#define SUNS 400u

static const float INV24 = F(5.9604644775390625e-8);

#define SHAFT_STEPS 24
static const float SHAFT_SPAN = F(0.92);
static const float SHAFT_REACH = F(0.55);
static const float SHAFT_DECAY = F(0.93);
static const float SHAFT_MARGIN = F(0.12);
static const float SHAFT_FLOOR = F(0.35);
static const float SHAFT_GLARE = F(0.5);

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

static float minf(float a, float b) { return a < b ? a : b; }
static float maxf(float a, float b) { return a > b ? a : b; }

/* The smaller of two integers. */
static int32_t up_to(int32_t i, int32_t limit) {
    if (i > limit) {
        return limit;
    }
    return i;
}

static float smoothstep_(float edge0, float edge1, float v) {
    if (edge0 == edge1) {
        if (v < edge0) {
            return F(0.0);
        }
        return F(1.0);
    }
    float t = minf(maxf((v - edge0) / (edge1 - edge0), F(0.0)), F(1.0));
    return t * t * (F(3.0) - F(2.0) * t);
}

/* The pictures and the sun a march reads. */
typedef struct {
    int32_t w;
    int32_t h;
    float sun_x;
    float sun_y;
} ShaftPlane;

/* The weight of a step at (sx, sy): 1 inside the picture, falling smoothly to 0
 * across `margin` pixels at its border. */
static float window_(ShaftPlane p, float sx, float sy, float margin) {
    if (sx < F(0.0) || sy < F(0.0) || sx >= (float)p.w || sy >= (float)p.h) {
        return F(0.0);
    }
    float nearest = minf(minf(sx, (float)p.w - sx), minf(sy, (float)p.h - sy));
    return smoothstep_(F(0.0), margin, nearest);
}

/* Rows `begin` up to `end` of the sky's share of the picture, one value for each
 * block of `step` by `step` pixels. */
static void sky_share(const int32_t *sids, int32_t sky, int32_t w, int32_t h, int32_t step, float *out,
                      int32_t begin, int32_t end) {
    int32_t gw = (w + step - 1) / step;
    for (int32_t gy = begin; gy < end; ++gy) {
        int32_t y0 = gy * step;
        int32_t y1 = up_to(y0 + step, h);
        for (int32_t gx = 0; gx < gw; ++gx) {
            int32_t x0 = gx * step;
            int32_t x1 = up_to(x0 + step, w);
            int32_t n = 0;
            for (int32_t y = y0; y < y1; ++y) {
                int64_t row = (int64_t)y * (int64_t)w;
                for (int32_t x = x0; x < x1; ++x) {
                    if (sids[row + (int64_t)x] == sky) {
                        n = n + 1;
                    }
                }
            }
            out[(int64_t)(gy * gw + gx)] = (float)n / (float)((x1 - x0) * (y1 - y0));
        }
    }
}

/* The march from the middle of block (gx, gy) toward the sun, reading the
 * averaged sky bilinearly. */
static float march_share(ShaftPlane p, const float *share, int32_t step, int32_t gx, int32_t gy) {
    int32_t gw = (p.w + step - 1) / step;
    int32_t gh = (p.h + step - 1) / step;
    float px = (float)(gx * step) + (float)step * F(0.5);
    float py = (float)(gy * step) + (float)step * F(0.5);
    float dx = p.sun_x - px;
    float dy = p.sun_y - py;
    float len = sqrtf(dx * dx + dy * dy);
    int32_t longest = p.w > p.h ? p.w : p.h;
    int32_t shortest = p.w < p.h ? p.w : p.h;
    float reach = SHAFT_REACH * (float)longest;
    float scale = minf(SHAFT_SPAN, reach / maxf(len, F(0.001)));
    float margin = SHAFT_MARGIN * (float)shortest;
    float inv = F(1.0) / (float)step;
    float step_x = dx * scale / (float)SHAFT_STEPS;
    float step_y = dy * scale / (float)SHAFT_STEPS;

    float sky = F(0.0);
    float seen = F(0.0);
    float total = F(0.0);
    float weight = F(1.0);
    float sx = px + step_x * F(0.5);
    float sy = py + step_y * F(0.5);
    for (int32_t k = 0; k < SHAFT_STEPS; ++k) {
        total = total + weight;
        float win = window_(p, sx, sy, margin);
        if (win > F(0.0)) {
            float fx = maxf(sx * inv - F(0.5), F(0.0));
            float fy = maxf(sy * inv - F(0.5), F(0.0));
            int32_t x0 = up_to((int32_t)fx, gw - 1);
            int32_t y0 = up_to((int32_t)fy, gh - 1);
            int32_t x1 = up_to(x0 + 1, gw - 1);
            int32_t y1 = up_to(y0 + 1, gh - 1);
            float tx = fx - (float)x0;
            float ty = fy - (float)y0;
            float top = share[(int64_t)(y0 * gw + x0)]
                + (share[(int64_t)(y0 * gw + x1)] - share[(int64_t)(y0 * gw + x0)]) * tx;
            float low = share[(int64_t)(y1 * gw + x0)]
                + (share[(int64_t)(y1 * gw + x1)] - share[(int64_t)(y1 * gw + x0)]) * tx;
            seen = seen + weight * win;
            sky = sky + weight * win * (top + (low - top) * ty);
        }
        weight = weight * SHAFT_DECAY;
        sx = sx + step_x;
        sy = sy + step_y;
    }
    float near_ = len / (SHAFT_GLARE * (float)longest);
    return (sky / maxf(seen, SHAFT_FLOOR * total)) / (F(1.0) + near_ * near_);
}

int main(void) {
    int32_t *sids = (int32_t *)calloc(921600, sizeof(int32_t));
    for (int32_t y = 0; y < H; ++y) {
        for (int32_t x = 0; x < W; ++x) {
            uint32_t cell = (uint32_t)(y >> 4) * 104729u + (uint32_t)(x >> 4) * 7919u + 0x1111u;
            int32_t id = 0;
            if (hash32(cell) % 100u >= 55u) {
                id = 1 + (int32_t)(hash32(cell + 1u) & 7u);
            }
            int32_t i = y * W + x;
            if ((hash32((uint32_t)i + 0xa5a5u) & 15u) == 0u) {
                id = id == 0 ? 3 : 0;
            }
            sids[i] = id;
        }
    }

    float *share = (float *)calloc(14400, sizeof(float));
    sky_share(sids, 0, W, H, STEP, share, 0, GH);
    int64_t share_sum = 0;
    for (int32_t i = 0; i < 14400; ++i) {
        share_sum = share_sum + (int64_t)(share[i] * F(1048576.0));
    }

    int64_t march_sum = 0;
    for (uint32_t s = 0; s < SUNS; ++s) {
        float sun_x = unit(hash32(s * 2u + 1u)) * F(1600.0) - F(160.0);
        float sun_y = unit(hash32(s * 2u + 2u)) * F(900.0) - F(90.0);
        ShaftPlane p;
        p.w = W;
        p.h = H;
        p.sun_x = sun_x;
        p.sun_y = sun_y;
        for (int32_t gy = 0; gy < GH; ++gy) {
            for (int32_t gx = 0; gx < GW; ++gx) {
                float v = march_share(p, share, STEP, gx, gy);
                march_sum = march_sum + (int64_t)(v * F(65536.0));
            }
        }
    }
    printf("%lld %lld\n", (long long)share_sum, (long long)march_sum);
    free(sids);
    free(share);
    return 0;
}
