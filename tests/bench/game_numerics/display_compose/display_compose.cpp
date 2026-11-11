/* Display composition of a software renderer: sharpen, bloom, vignette, grade,
 * tone table, sRGB table, dither, pack. A 1024 x 512 RGB f32 picture of hashed
 * radiance (a squared uniform plus a horizontal ramp) and a 512 x 256 RGB f32
 * "bloom" picture are composed into one i32 word per pixel, several times with
 * different exposures.
 * Per pixel: a 5-point sharpen of each channel clamped to the range of its
 * neighbours (interior pixels only), the exposure multiply, the bloom read
 * bilinearly at exactly 2x with the fixed weights 3/4 and 1/4 by carrying three
 * bloom columns along the row (one new column for every two pixels), a
 * vignette 1 - 0.9 r^2, luminance, a highlight desaturation whose single
 * division is taken only above a knee, a tone gain read from a 4097-entry f32
 * table by linear interpolation, the code of each channel from an 8193-entry
 * i32 table indexed by a two-segment linear index (split at 1/16), an integer
 * dither from a 64 x 64 tile, and shifts and ors into one word.
 * Stresses: stencil loads (nine per pixel; bounds checks in Axle), float -> int
 * conversions, table lookups, a predictable branch per pixel, and a row loop
 * that carries nine floats.
 * One line: the sum of all output words over all passes, then how many words
 * have a low byte of 255.
 * Equivalent to display_compose.{axle,c,rs}.
 *
 * Compile with:
 *   clang++ -O3 -std=c++17 -ffp-contract=off -fno-math-errno -o display_compose_cpp_o3 display_compose.cpp
 */

#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>

#define F(x) ((float)(x))

#define W 1024
#define H 512
#define HW 512
#define HH 256
#define PASSES 40

static const float INV24 = F(5.9604644775390625e-8);

#define TABLE 4096
static const float TONE_MAX = F(8.0);
static const float WORD_SPLIT = F(0.0625);
static const float WORD_LOW = F(65536.0);
static const float WORD_HIGH = F(4369.0);
#define DITHER_SIDE 64

static const float SHARPEN = F(0.5);
static const float VIGNETTE = F(0.9);
static const float LUMA_R = F(0.2126);
static const float LUMA_G = F(0.7152);
static const float LUMA_B = F(0.0722);
static const float CLIP_KNEE = F(1.0);
static const float CLIP_RANGE = F(1.0);
static const float CLIP_DESAT = F(0.6);
static const float GRADE = F(1.1);
static const float BLOOM_STRENGTH = F(0.5);
static const float BLOOM_GAIN = F(0.3);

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

static int32_t clamp_idx(int32_t i, int32_t n) {
    if (i < 0) {
        return 0;
    }
    if (i >= n) {
        return n - 1;
    }
    return i;
}

static float srgb_encode(float c) {
    if (c <= F(0.0031308)) {
        return c * F(12.92);
    }
    float s1 = sqrtf(c);
    float s2 = sqrtf(s1);
    float s3 = sqrtf(s2);
    return F(0.662002687) * s1 + F(0.684122060) * s2 - F(0.323583601) * s3 - F(0.0225411470) * c;
}

static float sharp(float c, float l, float r, float u, float d) {
    float lo = minf(minf(l, r), minf(u, d));
    float hi = maxf(maxf(l, r), maxf(u, d));
    float s = c + (c - (l + r + u + d) * F(0.25)) * SHARPEN;
    return minf(maxf(s, minf(lo, c)), maxf(hi, c));
}

static int32_t word_index(float x) {
    float c = minf(maxf(x, F(0.0)), F(1.0));
    if (c < WORD_SPLIT) {
        return (int32_t)(c * WORD_LOW + F(0.5));
    }
    return (int32_t)((c - WORD_SPLIT) * WORD_HIGH + (float)TABLE + F(0.5));
}

static void compose(const float *hdr, const float *lv1, const float *tone, const int32_t *word,
                    const int32_t *grain, int32_t *out, float exposure) {
    float kb = BLOOM_STRENGTH * BLOOM_GAIN;
    int bloom = kb > F(0.0);
    float k_near = kb * F(0.75);
    float k_far = kb * F(0.25);
    float inv_w = F(1.0) / (float)W;
    float inv_h = F(1.0) / (float)H;
    int32_t mask = DITHER_SIDE - 1;
    int64_t row = (int64_t)(W * 3);
    float tone_scale = (float)TABLE / TONE_MAX;
    for (int32_t y = 0; y < H; ++y) {
        float dy = ((float)y + F(0.5)) * inv_h - F(0.5);
        float dy2 = dy * dy;
        int inner = y > 0 && y < H - 1;
        int32_t dither_row = (y & mask) * DITHER_SIDE;

        int32_t by = y >> 1;
        int64_t row_a = (int64_t)((clamp_idx(by, HH) * HW) * 3);
        int64_t row_b = (int64_t)((clamp_idx(by + ((y & 1) * 2 - 1), HH) * HW) * 3);

        float pr = F(0.0), pg = F(0.0), pb = F(0.0);
        float cr = F(0.0), cg = F(0.0), cb = F(0.0);
        float nr = F(0.0), ng = F(0.0), nb = F(0.0);
        if (bloom) {
            nr = lv1[row_a] * k_near + lv1[row_b] * k_far;
            ng = lv1[row_a + 1] * k_near + lv1[row_b + 1] * k_far;
            nb = lv1[row_a + 2] * k_near + lv1[row_b + 2] * k_far;
            cr = nr;
            cg = ng;
            cb = nb;
        }
        int64_t at = (int64_t)((y * W) * 3);
        int64_t o = (int64_t)(y * W);
        for (int32_t x = 0; x < W; ++x) {
            float r = hdr[at];
            float g = hdr[at + 1];
            float b = hdr[at + 2];
            if (inner && x > 0 && x < W - 1) {
                r = sharp(r, hdr[at - 3], hdr[at + 3], hdr[at - row], hdr[at + row]);
                g = sharp(g, hdr[at - 2], hdr[at + 4], hdr[at - row + 1], hdr[at + row + 1]);
                b = sharp(b, hdr[at - 1], hdr[at + 5], hdr[at - row + 2], hdr[at + row + 2]);
            }
            r = r * exposure;
            g = g * exposure;
            b = b * exposure;
            if (bloom) {
                if ((x & 1) == 0) {
                    pr = cr;
                    pg = cg;
                    pb = cb;
                    cr = nr;
                    cg = ng;
                    cb = nb;
                    int64_t k = (int64_t)(clamp_idx((x >> 1) + 1, HW) * 3);
                    nr = lv1[row_a + k] * k_near + lv1[row_b + k] * k_far;
                    ng = lv1[row_a + k + 1] * k_near + lv1[row_b + k + 1] * k_far;
                    nb = lv1[row_a + k + 2] * k_near + lv1[row_b + k + 2] * k_far;
                    r = r + cr * F(0.75) + pr * F(0.25);
                    g = g + cg * F(0.75) + pg * F(0.25);
                    b = b + cb * F(0.75) + pb * F(0.25);
                } else {
                    r = r + cr * F(0.75) + nr * F(0.25);
                    g = g + cg * F(0.75) + ng * F(0.25);
                    b = b + cb * F(0.75) + nb * F(0.25);
                }
            }

            float dx = ((float)x + F(0.5)) * inv_w - F(0.5);
            float dim = F(1.0) - VIGNETTE * (dx * dx + dy2);
            r = r * dim;
            g = g * dim;
            b = b * dim;
            float grey = LUMA_R * r + LUMA_G * g + LUMA_B * b;
            float peak = maxf(maxf(r, maxf(g, b)), F(0.0));
            if (peak > CLIP_KNEE) {
                float fade = minf((peak - CLIP_KNEE) / (peak + CLIP_RANGE), F(1.0)) * CLIP_DESAT;
                r = r + (grey - r) * fade;
                g = g + (grey - g) * fade;
                b = b + (grey - b) * fade;
            }
            r = grey + (r - grey) * GRADE;
            g = grey + (g - grey) * GRADE;
            b = grey + (b - grey) * GRADE;
            float m = maxf(maxf(r, maxf(g, b)), F(0.0));
            float gain = F(0.0);
            if (m >= TONE_MAX) {
                gain = F(1.0) / (F(1.0) + F(0.25) * m);
            } else {
                float f = m * tone_scale;
                int32_t k = (int32_t)f;
                float lo = tone[k];
                gain = lo + (tone[k + 1] - lo) * (f - (float)k);
            }
            int32_t n = grain[dither_row + (x & mask)];
            out[o] = (((word[word_index(r * gain)] + n) >> 8) << 16)
                   | (((word[word_index(g * gain)] + n) >> 8) << 8)
                   | ((word[word_index(b * gain)] + n) >> 8);
            at += 3;
            o += 1;
        }
    }
}

int main(void) {
    float *hdr = (float *)calloc(1572864, sizeof(float));
    for (int32_t y = 0; y < H; ++y) {
        for (int32_t x = 0; x < W; ++x) {
            int32_t i0 = (y * W + x) * 3;
            float ramp = (float)x * F(0.0029296875);
            float u0 = unit(hash32((uint32_t)i0 + 0x3c000000u));
            float u1 = unit(hash32((uint32_t)i0 + 1u + 0x3c000000u));
            float u2 = unit(hash32((uint32_t)i0 + 2u + 0x3c000000u));
            hdr[i0] = u0 * u0 * F(1.5) + ramp;
            hdr[i0 + 1] = u1 * u1 * F(1.5) + ramp * F(0.8);
            hdr[i0 + 2] = u2 * u2 * F(1.5) + ramp * F(0.6);
        }
    }
    float *lv1 = (float *)calloc(393216, sizeof(float));
    for (int32_t i = 0; i < 393216; ++i) {
        float u = unit(hash32((uint32_t)i + 0x2b000000u));
        lv1[i] = u * u * F(2.0);
    }
    float *tone = (float *)calloc(4097, sizeof(float));
    for (int32_t i = 0; i < 4097; ++i) {
        float m = (float)i * F(0.001953125);
        tone[i] = F(1.0) / (F(1.0) + F(0.25) * m);
    }
    int32_t *word = (int32_t *)calloc(8193, sizeof(int32_t));
    for (int32_t i = 0; i < 8193; ++i) {
        float v = F(0.0);
        if (i < TABLE) {
            v = (float)i * (F(1.0) / WORD_LOW);
        } else {
            v = WORD_SPLIT + (float)(i - TABLE) / WORD_HIGH;
        }
        float e = minf(srgb_encode(minf(v, F(1.0))), F(1.0));
        word[i] = (int32_t)(e * F(65280.0) + F(0.5));
    }
    int32_t *grain = (int32_t *)calloc(4096, sizeof(int32_t));
    for (int32_t i = 0; i < 4096; ++i) {
        grain[i] = (int32_t)(hash32((uint32_t)i + 0x5bd1e995u) >> 24);
    }
    int32_t *out = (int32_t *)calloc(524288, sizeof(int32_t));

    int64_t total = 0;
    int64_t hot = 0;
    for (int32_t pass = 0; pass < PASSES; ++pass) {
        float exposure = F(0.5) + (float)pass * F(0.0625);
        compose(hdr, lv1, tone, word, grain, out, exposure);
        for (int32_t i = 0; i < 524288; ++i) {
            total += (int64_t)out[i];
            if ((out[i] & 255) == 255) {
                hot += 1;
            }
        }
    }
    printf("%lld %lld\n", (long long)total, (long long)hot);
    free(hdr);
    free(lv1);
    free(tone);
    free(word);
    free(grain);
    free(out);
    return 0;
}
