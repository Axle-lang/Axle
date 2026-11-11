// Bilinear and Catmull-Rom bicubic sampling of a 512 x 512 f32 image at
// hashed coordinates that run four texels past every edge, so the clamp-to-edge
// addressing is exercised on one sample in sixteen. The bicubic filter reads
// a 4 x 4 neighbourhood: sixteen clamped, indexed loads per sample.
// Stresses: array indexing with integer clamps (the bounds-check case: every
// index is clamped, so a compiler that can prove it removes the checks),
// f32 -> int floor, dependent multiply-add chains for the weights.
// One line: sum of the quantised bicubic results (x 4096, truncated), of the
// bilinear results, and how many bicubic results overshot 1.0.
// Equivalent to bicubic_sample.{axle,c,cpp}.
//
// Compile with:
//   rustc -C opt-level=3 -o bicubic_sample_rs_o3 bicubic_sample.rs

const W: i32 = 512;
const H: i32 = 512;
const N_SAMPLES: u32 = 60000000;

const INV24: f32 = 5.9604644775390625e-8;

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
fn ifloor(x: f32) -> i32 {
    let t = x as i32;
    if (t as f32) > x {
        return t - 1;
    }
    t
}

#[inline]
fn clampi(v: i32, lo: i32, hi: i32) -> i32 {
    if v < lo {
        return lo;
    }
    if v > hi {
        return hi;
    }
    v
}

#[inline]
fn texel(img: &[f32], x: i32, y: i32) -> f32 {
    img[(clampi(y, 0, H - 1) * W + clampi(x, 0, W - 1)) as usize]
}

#[inline]
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[inline]
fn bilinear(img: &[f32], u: f32, v: f32) -> f32 {
    let x0 = ifloor(u);
    let y0 = ifloor(v);
    let tx = u - (x0 as f32);
    let ty = v - (y0 as f32);
    let a = lerp(texel(img, x0, y0), texel(img, x0 + 1, y0), tx);
    let b = lerp(texel(img, x0, y0 + 1), texel(img, x0 + 1, y0 + 1), tx);
    lerp(a, b, ty)
}

#[inline]
fn row4(img: &[f32], y: i32, x0: i32, w0: f32, w1: f32, w2: f32, w3: f32) -> f32 {
    w0 * texel(img, x0 - 1, y) + w1 * texel(img, x0, y) + w2 * texel(img, x0 + 1, y)
        + w3 * texel(img, x0 + 2, y)
}

#[inline]
fn bicubic(img: &[f32], u: f32, v: f32) -> f32 {
    let x0 = ifloor(u);
    let y0 = ifloor(v);
    let tx = u - (x0 as f32);
    let ty = v - (y0 as f32);
    let xw0 = ((-0.5_f32 * tx + 1.0_f32) * tx - 0.5_f32) * tx;
    let xw1 = (1.5_f32 * tx - 2.5_f32) * tx * tx + 1.0_f32;
    let xw2 = ((-1.5_f32 * tx + 2.0_f32) * tx + 0.5_f32) * tx;
    let xw3 = (0.5_f32 * tx - 0.5_f32) * tx * tx;
    let yw0 = ((-0.5_f32 * ty + 1.0_f32) * ty - 0.5_f32) * ty;
    let yw1 = (1.5_f32 * ty - 2.5_f32) * ty * ty + 1.0_f32;
    let yw2 = ((-1.5_f32 * ty + 2.0_f32) * ty + 0.5_f32) * ty;
    let yw3 = (0.5_f32 * ty - 0.5_f32) * ty * ty;
    let r0 = row4(img, y0 - 1, x0, xw0, xw1, xw2, xw3);
    let r1 = row4(img, y0, x0, xw0, xw1, xw2, xw3);
    let r2 = row4(img, y0 + 1, x0, xw0, xw1, xw2, xw3);
    let r3 = row4(img, y0 + 2, x0, xw0, xw1, xw2, xw3);
    yw0 * r0 + yw1 * r1 + yw2 * r2 + yw3 * r3
}

fn main() {
    let mut img: Vec<f32> = vec![0.0; (W * H) as usize];
    for i in 0..(W * H) as usize {
        img[i] = unit(hash32(i as u32));
    }

    let mut cubic_sum: i64 = 0;
    let mut linear_sum: i64 = 0;
    let mut overshoot: i64 = 0;
    let mut i: u32 = 0;
    while i < N_SAMPLES {
        let u = unit(hash32(i.wrapping_mul(2).wrapping_add(0x51000000))) * 520.0_f32 - 4.0_f32;
        let v = unit(hash32(i.wrapping_mul(2).wrapping_add(0x51000001))) * 520.0_f32 - 4.0_f32;
        let c = bicubic(&img, u, v);
        let l = bilinear(&img, u, v);
        cubic_sum += (c * 4096.0_f32) as i64;
        linear_sum += (l * 4096.0_f32) as i64;
        if c > 1.0_f32 {
            overshoot += 1;
        }
        i += 1;
    }
    println!("{} {} {}", cubic_sum, linear_sum, overshoot);
}
