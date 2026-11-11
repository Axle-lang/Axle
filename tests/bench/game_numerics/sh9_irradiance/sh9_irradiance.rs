// Order-2 spherical harmonics (9 coefficients x RGB): projection of an
// analytic sky onto SH, then diffuse irradiance evaluation for many normals
// (Ramamoorthi & Hanrahan). Directions come from rejection sampling the unit
// ball with hashed coordinates and one sqrt and one division to normalise.
// The 27 projection accumulators are f64 in a heap array; the basis lives in
// a small f32 scratch array that is written and read back every sample.
// Stresses: small-array loads and stores in the hot loop (bounds checks in
// Axle), f32 -> f64 widening, a rejection loop with a data-dependent branch,
// a sqrt and a division per direction.
// One line: accepted projection samples, then the sums of the quantised
// irradiance (x 1024, truncated, clamped at zero) for R, G and B.
// Equivalent to sh9_irradiance.{axle,c,cpp}.
//
// Compile with:
//   rustc -C opt-level=3 -o sh9_irradiance_rs_o3 sh9_irradiance.rs

const N_PROJECT: i64 = 7000000;
const N_EVAL: i64 = 16000000;
const EVAL_SEED: u32 = 0x10000000;

const INV24: f32 = 5.9604644775390625e-8;

const Y00: f32 = 0.282095_f64 as f32;
const Y1: f32 = 0.488603_f64 as f32;
const Y2A: f32 = 1.092548_f64 as f32;
const Y2B: f32 = 0.315392_f64 as f32;
const Y2C: f32 = 0.546274_f64 as f32;

const SKY_R0: f32 = 0.9_f64 as f32;
const SKY_R1: f32 = 0.25_f64 as f32;
const SKY_G0: f32 = 0.8_f64 as f32;
const SKY_G1: f32 = 0.45_f64 as f32;
const SKY_B0: f32 = 0.7_f64 as f32;
const SKY_B1: f32 = 0.85_f64 as f32;
const SUN_X: f32 = 0.48_f64 as f32;
const SUN_Y: f32 = 0.64_f64 as f32;
const SUN_Z: f32 = 0.6_f64 as f32;
const EPS_R2: f32 = 1.0e-4_f64 as f32;

struct Rgb {
    r: f32,
    g: f32,
    b: f32,
}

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
fn sh_basis(b: &mut [f32], x: f32, y: f32, z: f32) {
    b[0] = Y00;
    b[1] = Y1 * y;
    b[2] = Y1 * z;
    b[3] = Y1 * x;
    b[4] = Y2A * (x * y);
    b[5] = Y2A * (y * z);
    b[6] = Y2B * (3.0_f32 * z * z - 1.0_f32);
    b[7] = Y2A * (x * z);
    b[8] = Y2C * (x * x - y * y);
}

// Radiance of the analytic sky seen along the unit vector (x, y, z).
#[inline]
fn sky(x: f32, y: f32, z: f32) -> Rgb {
    let t = 0.5_f32 * (y + 1.0_f32);
    let sd = x * SUN_X + y * SUN_Y + z * SUN_Z;
    let s = if sd > 0.0_f32 { sd } else { 0.0_f32 };
    let s2 = s * s;
    let s4 = s2 * s2;
    let s8 = s4 * s4;
    Rgb {
        r: (1.0_f32 - t) * SKY_R0 + t * SKY_R1 + s8 * 6.0_f32,
        g: (1.0_f32 - t) * SKY_G0 + t * SKY_G1 + s8 * 5.0_f32,
        b: (1.0_f32 - t) * SKY_B0 + t * SKY_B1 + s8 * 3.5_f32,
    }
}

fn main() {
    let mut acc: Vec<f64> = vec![0.0; 27];
    let mut basis: Vec<f32> = vec![0.0; 9];

    let mut accepted: i64 = 0;
    let mut a: u32 = 0;
    while accepted < N_PROJECT {
        let k = a.wrapping_mul(4);
        a += 1;
        let mut x = unit(hash32(k + 1)) * 2.0_f32 - 1.0_f32;
        let mut y = unit(hash32(k + 2)) * 2.0_f32 - 1.0_f32;
        let mut z = unit(hash32(k + 3)) * 2.0_f32 - 1.0_f32;
        let r2 = x * x + y * y + z * z;
        if r2 > 1.0_f32 || r2 < EPS_R2 {
            continue;
        }
        let inv = 1.0_f32 / r2.sqrt();
        x = x * inv;
        y = y * inv;
        z = z * inv;
        accepted += 1;
        let l = sky(x, y, z);
        sh_basis(&mut basis, x, y, z);
        for j in 0..9usize {
            acc[j * 3 + 0] += (l.r * basis[j]) as f64;
            acc[j * 3 + 1] += (l.g * basis[j]) as f64;
            acc[j * 3 + 2] += (l.b * basis[j]) as f64;
        }
    }

    // Fold in the 4 pi / N sphere weight and the cosine-lobe convolution.
    let w: f64 = 12.566370614359172 / (N_PROJECT as f64);
    let mut coef: Vec<f32> = vec![0.0; 27];
    for j in 0..9usize {
        let band: f64 = if j == 0 {
            3.141592653589793
        } else if j < 4 {
            2.0943951023931953
        } else {
            0.7853981633974483
        };
        for c in 0..3usize {
            coef[j * 3 + c] = (acc[j * 3 + c] * w * band) as f32;
        }
    }

    let mut er: i64 = 0;
    let mut eg: i64 = 0;
    let mut eb: i64 = 0;
    let mut e: u32 = 0;
    let mut done: i64 = 0;
    while done < N_EVAL {
        let k = e.wrapping_mul(4).wrapping_add(EVAL_SEED);
        e += 1;
        let mut x = unit(hash32(k + 1)) * 2.0_f32 - 1.0_f32;
        let mut y = unit(hash32(k + 2)) * 2.0_f32 - 1.0_f32;
        let mut z = unit(hash32(k + 3)) * 2.0_f32 - 1.0_f32;
        let r2 = x * x + y * y + z * z;
        if r2 > 1.0_f32 || r2 < EPS_R2 {
            continue;
        }
        let inv = 1.0_f32 / r2.sqrt();
        x = x * inv;
        y = y * inv;
        z = z * inv;
        done += 1;
        sh_basis(&mut basis, x, y, z);
        let mut sr = 0.0_f32;
        let mut sg = 0.0_f32;
        let mut sb = 0.0_f32;
        for j in 0..9usize {
            sr += coef[j * 3 + 0] * basis[j];
            sg += coef[j * 3 + 1] * basis[j];
            sb += coef[j * 3 + 2] * basis[j];
        }
        sr = if sr > 0.0_f32 { sr } else { 0.0_f32 };
        sg = if sg > 0.0_f32 { sg } else { 0.0_f32 };
        sb = if sb > 0.0_f32 { sb } else { 0.0_f32 };
        er += (sr * 1024.0_f32) as i64;
        eg += (sg * 1024.0_f32) as i64;
        eb += (sb * 1024.0_f32) as i64;
    }
    println!("{} {} {} {}", accepted, er, eg, eb);
}
