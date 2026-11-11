// Display composition of a software renderer: sharpen, bloom, vignette, grade,
// tone table, sRGB table, dither, pack. A 1024 x 512 RGB f32 picture of hashed
// radiance (a squared uniform plus a horizontal ramp) and a 512 x 256 RGB f32
// "bloom" picture are composed into one i32 word per pixel, several times with
// different exposures.
// Per pixel: a 5-point sharpen of each channel clamped to the range of its
// neighbours (interior pixels only), the exposure multiply, the bloom read
// bilinearly at exactly 2x with the fixed weights 3/4 and 1/4 by carrying three
// bloom columns along the row (one new column for every two pixels), a
// vignette 1 - 0.9 r^2, luminance, a highlight desaturation whose single
// division is taken only above a knee, a tone gain read from a 4097-entry f32
// table by linear interpolation, the code of each channel from an 8193-entry
// i32 table indexed by a two-segment linear index (split at 1/16), an integer
// dither from a 64 x 64 tile, and shifts and ors into one word.
// Stresses: stencil loads (nine per pixel, all bounds checked), float -> int
// conversions, table lookups, a predictable branch per pixel, and a row loop
// that carries nine floats.
// One line: the sum of all output words over all passes, then how many words
// have a low byte of 255.
// Equivalent to display_compose.{axle,c,cpp}.
//
// Compile with:
//   rustc -C opt-level=3 -o display_compose_rs_o3 display_compose.rs

const W: i32 = 1024;
const H: i32 = 512;
const HW: i32 = 512;
const HH: i32 = 256;
const PASSES: i32 = 40;

const INV24: f32 = 5.9604644775390625e-8;

const TABLE: i32 = 4096;
const TONE_MAX: f32 = 8.0_f64 as f32;
const WORD_SPLIT: f32 = 0.0625_f64 as f32;
const WORD_LOW: f32 = 65536.0_f64 as f32;
const WORD_HIGH: f32 = 4369.0_f64 as f32;
const DITHER_SIDE: i32 = 64;

const SHARPEN: f32 = 0.5_f64 as f32;
const VIGNETTE: f32 = 0.9_f64 as f32;
const LUMA_R: f32 = 0.2126_f64 as f32;
const LUMA_G: f32 = 0.7152_f64 as f32;
const LUMA_B: f32 = 0.0722_f64 as f32;
const CLIP_KNEE: f32 = 1.0_f64 as f32;
const CLIP_RANGE: f32 = 1.0_f64 as f32;
const CLIP_DESAT: f32 = 0.6_f64 as f32;
const GRADE: f32 = 1.1_f64 as f32;
const BLOOM_STRENGTH: f32 = 0.5_f64 as f32;
const BLOOM_GAIN: f32 = 0.3_f64 as f32;

fn hash32(x: u32) -> u32 {
    let mut h = x;
    h = h ^ (h >> 16);
    h = h.wrapping_mul(0x7feb352d);
    h = h ^ (h >> 15);
    h = h.wrapping_mul(0x846ca68b);
    h = h ^ (h >> 16);
    h
}

fn unit(h: u32) -> f32 {
    ((h >> 8) as f32) * INV24
}

fn minf(a: f32, b: f32) -> f32 {
    if a < b { a } else { b }
}

fn maxf(a: f32, b: f32) -> f32 {
    if a > b { a } else { b }
}

fn clamp_idx(i: i32, n: i32) -> i32 {
    if i < 0 {
        return 0;
    }
    if i >= n {
        return n - 1;
    }
    i
}

fn srgb_encode(c: f32) -> f32 {
    if c <= 0.0031308_f64 as f32 {
        return c * (12.92_f64 as f32);
    }
    let s1 = c.sqrt();
    let s2 = s1.sqrt();
    let s3 = s2.sqrt();
    (0.662002687_f64 as f32) * s1 + (0.684122060_f64 as f32) * s2 - (0.323583601_f64 as f32) * s3
        - (0.0225411470_f64 as f32) * c
}

fn sharp(c: f32, l: f32, r: f32, u: f32, d: f32) -> f32 {
    let lo = minf(minf(l, r), minf(u, d));
    let hi = maxf(maxf(l, r), maxf(u, d));
    let s = c + (c - (l + r + u + d) * 0.25_f32) * SHARPEN;
    minf(maxf(s, minf(lo, c)), maxf(hi, c))
}

fn word_index(x: f32) -> i32 {
    let c = minf(maxf(x, 0.0_f32), 1.0_f32);
    if c < WORD_SPLIT {
        return (c * WORD_LOW + 0.5_f32) as i32;
    }
    ((c - WORD_SPLIT) * WORD_HIGH + (TABLE as f32) + 0.5_f32) as i32
}

fn compose(hdr: &[f32], lv1: &[f32], tone: &[f32], word: &[i32], grain: &[i32], out: &mut [i32], exposure: f32) {
    let kb = BLOOM_STRENGTH * BLOOM_GAIN;
    let bloom = kb > 0.0_f32;
    let k_near = kb * 0.75_f32;
    let k_far = kb * 0.25_f32;
    let inv_w = 1.0_f32 / (W as f32);
    let inv_h = 1.0_f32 / (H as f32);
    let mask = DITHER_SIDE - 1;
    let row = (W * 3) as usize;
    let tone_scale = (TABLE as f32) / TONE_MAX;
    for y in 0..H {
        let dy = ((y as f32) + 0.5_f32) * inv_h - 0.5_f32;
        let dy2 = dy * dy;
        let inner = y > 0 && y < H - 1;
        let dither_row = (y & mask) * DITHER_SIDE;

        let by = y >> 1;
        let row_a = ((clamp_idx(by, HH) * HW) * 3) as usize;
        let row_b = ((clamp_idx(by + ((y & 1) * 2 - 1), HH) * HW) * 3) as usize;

        let mut pr = 0.0_f32;
        let mut pg = 0.0_f32;
        let mut pb = 0.0_f32;
        let mut cr = 0.0_f32;
        let mut cg = 0.0_f32;
        let mut cb = 0.0_f32;
        let mut nr = 0.0_f32;
        let mut ng = 0.0_f32;
        let mut nb = 0.0_f32;
        if bloom {
            nr = lv1[row_a] * k_near + lv1[row_b] * k_far;
            ng = lv1[row_a + 1] * k_near + lv1[row_b + 1] * k_far;
            nb = lv1[row_a + 2] * k_near + lv1[row_b + 2] * k_far;
            cr = nr;
            cg = ng;
            cb = nb;
        }
        let mut at = ((y * W) * 3) as usize;
        let mut o = (y * W) as usize;
        for x in 0..W {
            let mut r = hdr[at];
            let mut g = hdr[at + 1];
            let mut b = hdr[at + 2];
            if inner && x > 0 && x < W - 1 {
                r = sharp(r, hdr[at - 3], hdr[at + 3], hdr[at - row], hdr[at + row]);
                g = sharp(g, hdr[at - 2], hdr[at + 4], hdr[at - row + 1], hdr[at + row + 1]);
                b = sharp(b, hdr[at - 1], hdr[at + 5], hdr[at - row + 2], hdr[at + row + 2]);
            }
            r = r * exposure;
            g = g * exposure;
            b = b * exposure;
            if bloom {
                if (x & 1) == 0 {
                    pr = cr;
                    pg = cg;
                    pb = cb;
                    cr = nr;
                    cg = ng;
                    cb = nb;
                    let k = (clamp_idx((x >> 1) + 1, HW) * 3) as usize;
                    nr = lv1[row_a + k] * k_near + lv1[row_b + k] * k_far;
                    ng = lv1[row_a + k + 1] * k_near + lv1[row_b + k + 1] * k_far;
                    nb = lv1[row_a + k + 2] * k_near + lv1[row_b + k + 2] * k_far;
                    r = r + cr * 0.75_f32 + pr * 0.25_f32;
                    g = g + cg * 0.75_f32 + pg * 0.25_f32;
                    b = b + cb * 0.75_f32 + pb * 0.25_f32;
                } else {
                    r = r + cr * 0.75_f32 + nr * 0.25_f32;
                    g = g + cg * 0.75_f32 + ng * 0.25_f32;
                    b = b + cb * 0.75_f32 + nb * 0.25_f32;
                }
            }

            let dx = ((x as f32) + 0.5_f32) * inv_w - 0.5_f32;
            let dim = 1.0_f32 - VIGNETTE * (dx * dx + dy2);
            r = r * dim;
            g = g * dim;
            b = b * dim;
            let grey = LUMA_R * r + LUMA_G * g + LUMA_B * b;
            let peak = maxf(maxf(r, maxf(g, b)), 0.0_f32);
            if peak > CLIP_KNEE {
                let fade = minf((peak - CLIP_KNEE) / (peak + CLIP_RANGE), 1.0_f32) * CLIP_DESAT;
                r = r + (grey - r) * fade;
                g = g + (grey - g) * fade;
                b = b + (grey - b) * fade;
            }
            r = grey + (r - grey) * GRADE;
            g = grey + (g - grey) * GRADE;
            b = grey + (b - grey) * GRADE;
            let m = maxf(maxf(r, maxf(g, b)), 0.0_f32);
            let gain;
            if m >= TONE_MAX {
                gain = 1.0_f32 / (1.0_f32 + 0.25_f32 * m);
            } else {
                let f = m * tone_scale;
                let k = f as i32;
                let lo = tone[k as usize];
                gain = lo + (tone[(k + 1) as usize] - lo) * (f - (k as f32));
            }
            let n = grain[(dither_row + (x & mask)) as usize];
            out[o] = (((word[word_index(r * gain) as usize] + n) >> 8) << 16)
                | (((word[word_index(g * gain) as usize] + n) >> 8) << 8)
                | ((word[word_index(b * gain) as usize] + n) >> 8);
            at += 3;
            o += 1;
        }
    }
}

fn main() {
    let mut hdr: Vec<f32> = vec![0.0; 1572864];
    for y in 0..H {
        for x in 0..W {
            let i0 = (y * W + x) * 3;
            let ramp = (x as f32) * (0.0029296875_f64 as f32);
            let u0 = unit(hash32((i0 as u32).wrapping_add(0x3c000000)));
            let u1 = unit(hash32((i0 as u32).wrapping_add(1).wrapping_add(0x3c000000)));
            let u2 = unit(hash32((i0 as u32).wrapping_add(2).wrapping_add(0x3c000000)));
            let i0 = i0 as usize;
            hdr[i0] = u0 * u0 * 1.5_f32 + ramp;
            hdr[i0 + 1] = u1 * u1 * 1.5_f32 + ramp * (0.8_f64 as f32);
            hdr[i0 + 2] = u2 * u2 * 1.5_f32 + ramp * (0.6_f64 as f32);
        }
    }
    let mut lv1: Vec<f32> = vec![0.0; 393216];
    for i in 0..393216usize {
        let u = unit(hash32((i as u32).wrapping_add(0x2b000000)));
        lv1[i] = u * u * 2.0_f32;
    }
    let mut tone: Vec<f32> = vec![0.0; 4097];
    for i in 0..4097usize {
        let m = (i as f32) * 0.001953125_f32;
        tone[i] = 1.0_f32 / (1.0_f32 + 0.25_f32 * m);
    }
    let mut word: Vec<i32> = vec![0; 8193];
    for i in 0..8193i32 {
        let v;
        if i < TABLE {
            v = (i as f32) * (1.0_f32 / WORD_LOW);
        } else {
            v = WORD_SPLIT + ((i - TABLE) as f32) / WORD_HIGH;
        }
        let e = minf(srgb_encode(minf(v, 1.0_f32)), 1.0_f32);
        word[i as usize] = (e * 65280.0_f32 + 0.5_f32) as i32;
    }
    let mut grain: Vec<i32> = vec![0; 4096];
    for i in 0..4096usize {
        grain[i] = (hash32((i as u32).wrapping_add(0x5bd1e995)) >> 24) as i32;
    }
    let mut out: Vec<i32> = vec![0; 524288];

    let mut total: i64 = 0;
    let mut hot: i64 = 0;
    for pass in 0..PASSES {
        let exposure = 0.5_f32 + (pass as f32) * 0.0625_f32;
        compose(&hdr, &lv1, &tone, &word, &grain, &mut out, exposure);
        for i in 0..524288usize {
            total += out[i] as i64;
            if (out[i] & 255) == 255 {
                hot += 1;
            }
        }
    }
    println!("{} {}", total, hot);
}
