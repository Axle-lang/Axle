// 2D value noise and fractal Brownian motion: an integer-hash lattice,
// smoothstep interpolation, five octaves (lacunarity 2, gain 0.5), sampled on
// a 1024 x 1024 grid for several passes, each pass shifted by a whole number
// of lattice cells. Stresses: integer hashing feeding float lerps, a hand
// written floor, f32 multiply-add chains, and a call tree of small functions
// (noise -> lattice -> hash) the optimiser has to flatten.
// One line: sum of the quantised fbm values (x 65536, truncated), then the
// largest quantised value seen.
// Equivalent to fbm_noise.{axle,c,cpp}.
//
// Compile with:
//   rustc -C opt-level=3 -o fbm_noise_rs_o3 fbm_noise.rs

const SIZE: i32 = 1024;
const PASSES: i32 = 16;
const OCTAVES: u32 = 5;

const INV24: f32 = 5.9604644775390625e-8;
const STEP: f32 = 0.015625;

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
fn ifloor(x: f32) -> i32 {
    let t = x as i32;
    if (t as f32) > x {
        return t - 1;
    }
    t
}

#[inline]
fn lattice(ix: i32, iy: i32, oct: u32) -> f32 {
    let h = hash32(
        ((ix as u32).wrapping_mul(0x27d4eb2d))
            ^ ((iy as u32).wrapping_mul(0x165667b1))
            ^ (oct.wrapping_mul(0x9e3779b9)),
    );
    ((h >> 8) as f32) * INV24
}

#[inline]
fn smooth(t: f32) -> f32 {
    t * t * (3.0_f32 - 2.0_f32 * t)
}

#[inline]
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[inline]
fn noise(x: f32, y: f32, oct: u32) -> f32 {
    let ix = ifloor(x);
    let iy = ifloor(y);
    let sx = smooth(x - (ix as f32));
    let sy = smooth(y - (iy as f32));
    let v00 = lattice(ix, iy, oct);
    let v10 = lattice(ix + 1, iy, oct);
    let v01 = lattice(ix, iy + 1, oct);
    let v11 = lattice(ix + 1, iy + 1, oct);
    lerp(lerp(v00, v10, sx), lerp(v01, v11, sx), sy)
}

#[inline]
fn fbm(x: f32, y: f32) -> f32 {
    let mut sum = 0.0_f32;
    let mut amp = 0.5_f32;
    let mut freq = 1.0_f32;
    for o in 0..OCTAVES {
        sum += amp * noise(x * freq, y * freq, o);
        freq = freq * 2.0_f32;
        amp = amp * 0.5_f32;
    }
    sum
}

fn main() {
    let mut total: i64 = 0;
    let mut best: i64 = 0;
    for pass in 0..PASSES {
        let off = (pass * 7) as f32;
        for py in 0..SIZE {
            let y = (py as f32) * STEP + off;
            for px in 0..SIZE {
                let x = (px as f32) * STEP + off;
                let q = (fbm(x, y) * 65536.0_f32) as i64;
                total += q;
                if q > best {
                    best = q;
                }
            }
        }
    }
    println!("{} {}", total, best);
}
