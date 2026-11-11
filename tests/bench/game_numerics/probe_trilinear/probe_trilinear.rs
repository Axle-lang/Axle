// Trilinear light-probe lookups in a 48 x 48 x 48 grid of RGB f32 probes
// (1.3 MB of interleaved floats). Each sample is a hashed position inside the
// grid; the lookup floors it to a cell (clamped to the last cell), reads the
// eight corner probes for all three channels, and blends them with seven
// lerps per channel.
// Stresses: indexed gathers from a 3D array (24 loads per sample, bounds
// checks in Axle), index arithmetic in i32, f32 lerp chains.
// One line: the sums of the quantised R, G and B results (x 1024,
// truncated).
// Equivalent to probe_trilinear.{axle,c,cpp}.
//
// Compile with:
//   rustc -C opt-level=3 -o probe_trilinear_rs_o3 probe_trilinear.rs

const D: i32 = 48;
const N_SAMPLES: u32 = 40000000;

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
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[inline]
fn cell(p: f32) -> i32 {
    let i = p as i32;
    if i > D - 2 { D - 2 } else { i }
}

#[inline]
fn trilinear(probes: &[f32], i000: i32, tx: f32, ty: f32, tz: f32, c: i32) -> f32 {
    let sx = 3;
    let sy = D * 3;
    let sz = D * D * 3;
    let at = |o: i32| probes[(i000 + o + c) as usize];
    let c00 = lerp(at(0), at(sx), tx);
    let c10 = lerp(at(sy), at(sy + sx), tx);
    let c01 = lerp(at(sz), at(sz + sx), tx);
    let c11 = lerp(at(sz + sy), at(sz + sy + sx), tx);
    let c0 = lerp(c00, c10, ty);
    let c1 = lerp(c01, c11, ty);
    lerp(c0, c1, tz)
}

fn main() {
    let n = (D * D * D * 3) as usize;
    let mut probes: Vec<f32> = vec![0.0; n];
    for i in 0..n {
        probes[i] = unit(hash32((i as u32).wrapping_add(0x5b000000))) * 4.0_f32;
    }

    let mut sr: i64 = 0;
    let mut sg: i64 = 0;
    let mut sb: i64 = 0;
    let mut i: u32 = 0;
    while i < N_SAMPLES {
        let k = i.wrapping_mul(4);
        let x = unit(hash32(k + 1)) * 47.0_f32;
        let y = unit(hash32(k + 2)) * 47.0_f32;
        let z = unit(hash32(k + 3)) * 47.0_f32;
        let ix = cell(x);
        let iy = cell(y);
        let iz = cell(z);
        let tx = x - (ix as f32);
        let ty = y - (iy as f32);
        let tz = z - (iz as f32);
        let i000 = ((iz * D + iy) * D + ix) * 3;
        sr += (trilinear(&probes, i000, tx, ty, tz, 0) * 1024.0_f32) as i64;
        sg += (trilinear(&probes, i000, tx, ty, tz, 1) * 1024.0_f32) as i64;
        sb += (trilinear(&probes, i000, tx, ty, tz, 2) * 1024.0_f32) as i64;
        i += 1;
    }
    println!("{} {} {}", sr, sg, sb);
}
