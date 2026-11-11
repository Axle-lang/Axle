// Interpolation of a sparse light signal with a validity test, as a renderer
// that traces one pixel in sixteen and fills the rest does. A 1024 x 512
// picture carries an i32 plane id and an f32 x 3 position per pixel (large flat
// regions of 128 x 128 pixels, with about three thousand small 3 x 3 islands of
// other ids), and a light sample (f32 x 3) at every 4th pixel each way. For
// every other pixel the four surrounding samples are blended bilinearly,
// restricted to those whose pixel has the same id and renormalised; if none has,
// the heaviest sample whose id has the same low 3 bits and whose position is at
// a similar distance from the eye (|da - db| <= 0.15 max(da, db) + 0.5, two
// square roots) is taken; else the pixel gets zero. The result goes to an
// f32 x 3 output. 128 passes, each with the eye moved a little.
// The four sample corners and their weights travel as a 12-field struct passed
// by value to the helper `shared_light`; the helper is not inlined by hand.
// Stresses: gathered loads from three arrays (all bounds checked), unpredictable
// branches (the islands), a 12-field struct by value, short sqrt chains, a
// struct whose arrays are reloaded across the loop.
// One line: the sum of all outputs over all passes (x 256, truncated), then the
// number of pixels taken by the blend, by the nearest compatible sample, and by
// neither.
// Equivalent to sparse_fill.{axle,c,cpp}.
//
// Compile with:
//   rustc -C opt-level=3 -o sparse_fill_rs_o3 sparse_fill.rs

const W: i32 = 1024;
const H: i32 = 512;
const S: i32 = 4;
const GW: i32 = 256;
const GH: i32 = 128;
const PASSES: i32 = 128;

const INV24: f32 = 5.9604644775390625e-8;
const EPS: f32 = 1.0e-4_f64 as f32;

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

#[derive(Clone, Copy)]
struct V3 {
    x: f32,
    y: f32,
    z: f32,
}

// The corners of the sample cell around a pixel: their pixels, their places in
// the light grid and their bilinear weights.
#[derive(Clone, Copy)]
struct Corners {
    a: i64,
    b: i64,
    c: i64,
    d: i64,
    ga: i64,
    gb: i64,
    gc: i64,
    gd: i64,
    wa: f32,
    wb: f32,
    wc: f32,
    wd: f32,
}

// The light a pixel takes and which path gave it: 0 blend, 1 nearest compatible, 2 none.
#[derive(Clone, Copy)]
struct Lit {
    x: f32,
    y: f32,
    z: f32,
    path: i32,
}

fn clamp_idx(v: i32, lo: i32, hi: i32) -> i32 {
    if v < lo {
        return lo;
    }
    if v > hi {
        return hi;
    }
    v
}

// True when two hit points lie at about the same distance from the eye.
fn similar(a: V3, b: V3, eye: V3) -> bool {
    let ax = a.x - eye.x;
    let ay = a.y - eye.y;
    let az = a.z - eye.z;
    let bx = b.x - eye.x;
    let by = b.y - eye.y;
    let bz = b.z - eye.z;
    let da = (ax * ax + ay * ay + az * az).sqrt();
    let db = (bx * bx + by * by + bz * bz).sqrt();
    let d = da - db;
    let ad = if d < 0.0_f32 { -d } else { d };
    let mx = if da > db { da } else { db };
    ad <= (0.15_f64 as f32) * mx + 0.5_f32
}

struct Frame {
    sid: Vec<i32>,
    pos: Vec<f32>,
    light: Vec<f32>,
    out: Vec<f32>,
    n0: i64,
    n1: i64,
    n2: i64,
}

// True when the sample at pixel `at` faces `face` at about the distance of `pos`.
fn kin(f: &Frame, at: i64, face: i32, pos: V3, eye: V3) -> bool {
    let s = f.sid[at as usize];
    let q = V3 {
        x: f.pos[(at * 3) as usize],
        y: f.pos[(at * 3 + 1) as usize],
        z: f.pos[(at * 3 + 2) as usize],
    };
    s >= 0 && (s & 7) == face && similar(q, pos, eye)
}

// The light the four samples at `k` give a pixel on the plane `sid` at `pos`:
// their bilinear blend over those on the same plane, else the heaviest of
// those facing the same way at about the same distance, else nothing.
fn shared_light(f: &Frame, k: Corners, sid: i32, pos: V3, eye: V3) -> Lit {
    let mut sx = 0.0_f32;
    let mut sy = 0.0_f32;
    let mut sz = 0.0_f32;
    let mut weight = 0.0_f32;
    if f.sid[k.a as usize] == sid {
        sx = sx + f.light[(k.ga * 3) as usize] * k.wa;
        sy = sy + f.light[(k.ga * 3 + 1) as usize] * k.wa;
        sz = sz + f.light[(k.ga * 3 + 2) as usize] * k.wa;
        weight = weight + k.wa;
    }
    if f.sid[k.b as usize] == sid {
        sx = sx + f.light[(k.gb * 3) as usize] * k.wb;
        sy = sy + f.light[(k.gb * 3 + 1) as usize] * k.wb;
        sz = sz + f.light[(k.gb * 3 + 2) as usize] * k.wb;
        weight = weight + k.wb;
    }
    if f.sid[k.c as usize] == sid {
        sx = sx + f.light[(k.gc * 3) as usize] * k.wc;
        sy = sy + f.light[(k.gc * 3 + 1) as usize] * k.wc;
        sz = sz + f.light[(k.gc * 3 + 2) as usize] * k.wc;
        weight = weight + k.wc;
    }
    if f.sid[k.d as usize] == sid {
        sx = sx + f.light[(k.gd * 3) as usize] * k.wd;
        sy = sy + f.light[(k.gd * 3 + 1) as usize] * k.wd;
        sz = sz + f.light[(k.gd * 3 + 2) as usize] * k.wd;
        weight = weight + k.wd;
    }
    if weight > EPS {
        let inv = 1.0_f32 / weight;
        return Lit { x: sx * inv, y: sy * inv, z: sz * inv, path: 0 };
    }
    let face = sid & 7;
    let mut best = 0.0_f32;
    let mut from: i64 = -1;
    if k.wa > best && kin(f, k.a, face, pos, eye) {
        best = k.wa;
        from = k.ga;
    }
    if k.wb > best && kin(f, k.b, face, pos, eye) {
        best = k.wb;
        from = k.gb;
    }
    if k.wc > best && kin(f, k.c, face, pos, eye) {
        best = k.wc;
        from = k.gc;
    }
    if k.wd > best && kin(f, k.d, face, pos, eye) {
        best = k.wd;
        from = k.gd;
    }
    if from < 0 {
        return Lit { x: 0.0, y: 0.0, z: 0.0, path: 2 };
    }
    Lit {
        x: f.light[(from * 3) as usize],
        y: f.light[(from * 3 + 1) as usize],
        z: f.light[(from * 3 + 2) as usize],
        path: 1,
    }
}

// Fills every pixel that is not a sample from the samples around it.
fn fill(f: &mut Frame, eye: V3) {
    let inv_s = 1.0_f32 / (S as f32);
    let mut c0: i64 = 0;
    let mut c1: i64 = 0;
    let mut c2: i64 = 0;
    for y in 0..H {
        let gy0 = y / S;
        let gy1 = clamp_idx(gy0 + 1, 0, GH - 1);
        let ty = ((y - gy0 * S) as f32) * inv_s;
        for x in 0..W {
            let gx0 = x / S;
            if gx0 * S == x && gy0 * S == y {
                continue;
            }
            let gx1 = clamp_idx(gx0 + 1, 0, GW - 1);
            let tx = ((x - gx0 * S) as f32) * inv_s;
            let i = (y * W + x) as i64;
            let k = Corners {
                a: ((gy0 * S) * W + gx0 * S) as i64,
                b: ((gy0 * S) * W + gx1 * S) as i64,
                c: ((gy1 * S) * W + gx0 * S) as i64,
                d: ((gy1 * S) * W + gx1 * S) as i64,
                ga: (gy0 * GW + gx0) as i64,
                gb: (gy0 * GW + gx1) as i64,
                gc: (gy1 * GW + gx0) as i64,
                gd: (gy1 * GW + gx1) as i64,
                wa: (1.0_f32 - tx) * (1.0_f32 - ty),
                wb: tx * (1.0_f32 - ty),
                wc: (1.0_f32 - tx) * ty,
                wd: tx * ty,
            };
            let p = V3 {
                x: f.pos[(i * 3) as usize],
                y: f.pos[(i * 3 + 1) as usize],
                z: f.pos[(i * 3 + 2) as usize],
            };
            let lit = shared_light(f, k, f.sid[i as usize], p, eye);
            f.out[(i * 3) as usize] = lit.x;
            f.out[(i * 3 + 1) as usize] = lit.y;
            f.out[(i * 3 + 2) as usize] = lit.z;
            if lit.path == 0 {
                c0 = c0 + 1;
            } else if lit.path == 1 {
                c1 = c1 + 1;
            } else {
                c2 = c2 + 1;
            }
        }
    }
    f.n0 = f.n0 + c0;
    f.n1 = f.n1 + c1;
    f.n2 = f.n2 + c2;
}

fn main() {
    let mut sid: Vec<i32> = vec![0; 524288];
    let mut pos: Vec<f32> = vec![0.0; 1572864];
    for y in 0..H {
        for x in 0..W {
            let rh = hash32(((x >> 7) as u32).wrapping_mul(7919).wrapping_add(((y >> 7) as u32).wrapping_mul(104729)).wrapping_add(0x77));
            let mut id = ((((rh >> 4) & 63) * 8) + (rh & 7)) as i32;
            let ch = hash32(((x >> 3) as u32).wrapping_mul(31337).wrapping_add(((y >> 3) as u32).wrapping_mul(2713)).wrapping_add(0x99));
            if (ch & 7) < 3 {
                let ox = ((ch >> 3) % 6) as i32;
                let oy = ((ch >> 8) % 6) as i32;
                let lx = x & 7;
                let ly = y & 7;
                if lx >= ox && lx < ox + 3 && ly >= oy && ly < oy + 3 {
                    let ih = hash32(ch.wrapping_add(0x1234));
                    let mut low = ((ih >> 9) & 7) as i32;
                    if ((ih >> 20) & 1) == 0 {
                        low = id & 7;
                    }
                    id = ((((ih >> 12) & 63) * 8) as i32) + low;
                }
            }
            let i = (y * W + x) as usize;
            sid[i] = id;
            pos[i * 3] = (x as f32) * (0.0625_f64 as f32) + (((id * 37) & 15) as f32) * 0.5_f32;
            pos[i * 3 + 1] = (y as f32) * (0.0625_f64 as f32) + (((id * 53) & 15) as f32) * 0.5_f32;
            pos[i * 3 + 2] = 4.0_f32 + (((id >> 3) & 63) as f32) * 0.5_f32;
        }
    }
    let mut light: Vec<f32> = vec![0.0; 98304];
    for i in 0..98304usize {
        light[i] = unit(hash32((i as u32).wrapping_add(0x6d000000))) * 4.0_f32;
    }
    let out: Vec<f32> = vec![0.0; 1572864];

    let mut fr = Frame { sid, pos, light, out, n0: 0, n1: 0, n2: 0 };
    let mut total: i64 = 0;
    for pass in 0..PASSES {
        let p = pass as f32;
        let eye = V3 {
            x: 20.0_f32 + p * 1.5_f32,
            y: 10.0_f32 - p * (0.75_f64 as f32),
            z: -8.0_f32 + p * 0.5_f32,
        };
        fill(&mut fr, eye);
        for i in 0..1572864usize {
            total = total + ((fr.out[i] * 256.0_f32) as i64);
        }
    }
    println!("{} {} {} {}", total, fr.n0, fr.n1, fr.n2);
}
