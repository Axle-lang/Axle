// Tone mapping and sRGB encoding of an HDR f32 buffer. A 1024 x 1024 RGB
// image of hashed radiance (a squared uniform, scaled to [0, 16)) is
// tone mapped several times with different exposures. Per channel: exposure
// multiply, the Narkowicz ACES fit (a rational function, one division), a
// clamp, then the sRGB transfer curve. pow() is replaced by Tardif's
// sqrt-based polynomial fit (three IEEE-exact square roots), so every
// language computes the same value; the linear toe below 0.0031308 is kept.
// The result is rounded to u8 and stored in an output buffer.
// Stresses: streaming f32 loads and u8 stores over 12 MB + 3 MB (memory
// bandwidth plus compute), a division and three sqrts per channel, float
// clamps and a float -> u8 conversion, a branch the optimiser may turn into
// a select.
// One line: the sum of all output bytes over all passes, then how many
// output bytes were saturated at 255.
// Equivalent to tonemap_srgb.{axle,c,cpp}.
//
// Compile with:
//   rustc -C opt-level=3 -o tonemap_srgb_rs_o3 tonemap_srgb.rs

const PIXELS: usize = 1048576;
const PASSES: i32 = 60;

const INV24: f32 = 5.9604644775390625e-8;

const A_C: f32 = 2.51_f64 as f32;
const A_D: f32 = 0.03_f64 as f32;
const A_E: f32 = 2.43_f64 as f32;
const A_F: f32 = 0.59_f64 as f32;
const A_G: f32 = 0.14_f64 as f32;
const TOE: f32 = 0.0031308_f64 as f32;
const TOE_SLOPE: f32 = 12.92_f64 as f32;
const P1: f32 = 0.662002687_f64 as f32;
const P2: f32 = 0.684122060_f64 as f32;
const P3: f32 = 0.323583601_f64 as f32;
const P4: f32 = 0.0225411470_f64 as f32;

#[inline]
fn hash32(x: u32) -> u32 {
    let mut h = x;
    h = h ^ (h >> 16);
    h = h.wrapping_mul(0x7feb352d);
    h = h ^ (h >> 15);
    h = h.wrapping_mul(0x846ca68b);
    h = h ^ (h >> 16);
    h
}

#[inline]
fn unit(h: u32) -> f32 {
    ((h >> 8) as f32) * INV24
}

#[inline]
fn aces(x: f32) -> f32 {
    (x * (A_C * x + A_D)) / (x * (A_E * x + A_F) + A_G)
}

#[inline]
fn srgb_encode(c: f32) -> f32 {
    if c <= TOE {
        return c * TOE_SLOPE;
    }
    let s1 = c.sqrt();
    let s2 = s1.sqrt();
    let s3 = s2.sqrt();
    P1 * s1 + P2 * s2 - P3 * s3 - P4 * c
}

#[inline]
fn to_byte(v: f32) -> u8 {
    let c = if v < 0.0_f32 { 0.0_f32 } else if v > 1.0_f32 { 1.0_f32 } else { v };
    (c * 255.0_f32 + 0.5_f32) as u8
}

fn main() {
    let mut hdr: Vec<f32> = vec![0.0; PIXELS * 3];
    let mut out: Vec<u8> = vec![0; PIXELS * 3];
    for i in 0..PIXELS * 3 {
        let u = unit(hash32((i as u32).wrapping_add(0x3c000000)));
        hdr[i] = u * u * 16.0_f32;
    }

    let mut total: i64 = 0;
    let mut saturated: i64 = 0;
    for pass in 0..PASSES {
        let exposure = 0.25_f32 + (pass as f32) * 0.125_f32;
        for i in 0..PIXELS * 3 {
            let mapped = aces(hdr[i] * exposure);
            out[i] = to_byte(srgb_encode(mapped));
        }
        for i in 0..PIXELS * 3 {
            total += out[i] as i64;
            if out[i] == 255 {
                saturated += 1;
            }
        }
    }
    println!("{} {}", total, saturated);
}
