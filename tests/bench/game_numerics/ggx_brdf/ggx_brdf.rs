// Cook-Torrance GGX BRDF evaluated over many (N, V, L, roughness) samples:
// GGX normal distribution, Smith-Schlick geometry, Schlick Fresnel, plus a
// Lambert diffuse term, all f32. 4096 hashed unit-vector triples are built
// once (rejection sampling the ball, then one sqrt and one division each);
// the timed loop walks them again and again, pairing every triple with one of
// sixteen roughness values. The half vector costs a sqrt and a division per
// sample; the BRDF itself two more divisions, each guarded.
// Stresses: dense f32 arithmetic with several divides, small-array loads
// (bounds checks in Axle), early-out branches on facing tests.
// One line: samples that faced the light, then the sum of the quantised
// BRDF x cosine (x 256, clamped at 64 before quantising, truncated).
// Equivalent to ggx_brdf.{axle,c,cpp}.
//
// Compile with:
//   rustc -C opt-level=3 -o ggx_brdf_rs_o3 ggx_brdf.rs

const SETS: usize = 4096;
const N_EVAL: u32 = 250000000;

const INV24: f32 = 5.9604644775390625e-8;
const PI: f32 = 3.141592653589793_f64 as f32;
const F0: f32 = 0.04_f64 as f32;
const EPS: f32 = 1.0e-6_f64 as f32;
const EPS_H2: f32 = 1.0e-12_f64 as f32;
const EPS_R2: f32 = 1.0e-4_f64 as f32;

struct V3 {
    x: f32,
    y: f32,
    z: f32,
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

// A hashed unit vector: the first of 16 rejection attempts that lands in the
// ball, normalised; (0, 0, 1) if none does.
fn unit_vector(base: u32) -> V3 {
    for a in 0..16u32 {
        let k = base + a * 4;
        let x = unit(hash32(k + 1)) * 2.0_f32 - 1.0_f32;
        let y = unit(hash32(k + 2)) * 2.0_f32 - 1.0_f32;
        let z = unit(hash32(k + 3)) * 2.0_f32 - 1.0_f32;
        let r2 = x * x + y * y + z * z;
        if r2 > 1.0_f32 || r2 < EPS_R2 {
            continue;
        }
        let inv = 1.0_f32 / r2.sqrt();
        return V3 { x: x * inv, y: y * inv, z: z * inv };
    }
    V3 { x: 0.0, y: 0.0, z: 1.0 }
}

fn main() {
    let mut vecs: Vec<f32> = vec![0.0; SETS * 9];
    let mut rough: Vec<f32> = vec![0.0; 16];
    for i in 0..SETS {
        for m in 0..3usize {
            let v = unit_vector(((i * 3 + m) as u32) * 64);
            vecs[i * 9 + m * 3 + 0] = v.x;
            vecs[i * 9 + m * 3 + 1] = v.y;
            vecs[i * 9 + m * 3 + 2] = v.z;
        }
    }
    for j in 0..16usize {
        rough[j] = 0.04_f64 as f32 + (j as f32) * 0.06_f64 as f32;
    }

    let mut facing: i64 = 0;
    let mut sum: i64 = 0;
    let mut i: u32 = 0;
    while i < N_EVAL {
        let s = (i & (SETS as u32 - 1)) as usize;
        let r = rough[((i >> 12) & 15) as usize];
        let nx = vecs[s * 9 + 0];
        let ny = vecs[s * 9 + 1];
        let nz = vecs[s * 9 + 2];
        let vx = vecs[s * 9 + 3];
        let vy = vecs[s * 9 + 4];
        let vz = vecs[s * 9 + 5];
        let lx = vecs[s * 9 + 6];
        let ly = vecs[s * 9 + 7];
        let lz = vecs[s * 9 + 8];
        i += 1;

        let ndl = nx * lx + ny * ly + nz * lz;
        let ndv = nx * vx + ny * vy + nz * vz;
        if ndl <= 0.0_f32 || ndv <= 0.0_f32 {
            continue;
        }
        let mut hx = vx + lx;
        let mut hy = vy + ly;
        let mut hz = vz + lz;
        let h2 = hx * hx + hy * hy + hz * hz;
        if h2 < EPS_H2 {
            continue;
        }
        let hinv = 1.0_f32 / h2.sqrt();
        hx = hx * hinv;
        hy = hy * hinv;
        hz = hz * hinv;
        let ndh = nx * hx + ny * hy + nz * hz;
        let vdh = vx * hx + vy * hy + vz * hz;
        facing += 1;

        let a = r * r;
        let a2 = a * a;
        let dd = ndh * ndh * (a2 - 1.0_f32) + 1.0_f32;
        let d = a2 / (PI * dd * dd);

        let kk = (r + 1.0_f32) * (r + 1.0_f32) / 8.0_f32;
        let g1l = ndl / (ndl * (1.0_f32 - kk) + kk);
        let g1v = ndv / (ndv * (1.0_f32 - kk) + kk);
        let g = g1l * g1v;

        let m = 1.0_f32 - vdh;
        let m2 = m * m;
        let fr = F0 + (1.0_f32 - F0) * (m2 * m2 * m);

        let denom = 4.0_f32 * ndl * ndv;
        let spec = if denom > EPS { d * g * fr / denom } else { 0.0_f32 };
        let diffuse = (1.0_f32 - fr) * (1.0_f32 / PI);
        let lo = (diffuse + spec) * ndl;
        let clamped = if lo < 64.0_f32 { lo } else { 64.0_f32 };
        sum += (clamped * 256.0_f32) as i64;
    }
    println!("{} {}", facing, sum);
}
