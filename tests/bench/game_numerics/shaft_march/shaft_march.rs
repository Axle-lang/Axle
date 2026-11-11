// Screen-space light-shaft march over a prefiltered sky mask. A 1280 x 720 i32
// id picture is built from the hash (blocks of 16 x 16 pixels that are mostly
// "sky" or mostly something else, with a pixel of noise in sixteen), the share
// of sky in every 8 x 8 block is computed once (a 160 x 90 f32 picture), and
// then for every block a 24-step march toward a moving "sun" pixel reads that
// share picture bilinearly. Each step is weighted by a smooth window that falls
// to zero at the picture border and by a weight that decays geometrically
// along the march; the result is the weighted share of sky seen, divided by
// the larger of the weight seen and a floor, attenuated with the distance to
// the sun. The march is repeated for 400 sun positions, some outside the
// picture.
// Stresses: bilinear reads with clamps (four loads per step, index clamping),
// float -> int conversions, a branch on the window, a small inner loop with a
// carried product (the decaying weight) and carried positions, a sqrt and two
// divisions per march.
// One line: the sum over the share picture (x 2^20, truncated), then the sum
// over all marches (x 2^16, truncated).
// Equivalent to shaft_march.{axle,c,cpp}.
//
// Compile with:
//   rustc -C opt-level=3 -o shaft_march_rs_o3 shaft_march.rs

const W: i32 = 1280;
const H: i32 = 720;
const STEP: i32 = 8;
const GW: i32 = 160;
const GH: i32 = 90;
const SUNS: u32 = 400;

const INV24: f32 = 5.9604644775390625e-8;

const SHAFT_STEPS: i32 = 24;
const SHAFT_SPAN: f32 = 0.92_f64 as f32;
const SHAFT_REACH: f32 = 0.55_f64 as f32;
const SHAFT_DECAY: f32 = 0.93_f64 as f32;
const SHAFT_MARGIN: f32 = 0.12_f64 as f32;
const SHAFT_FLOOR: f32 = 0.35_f64 as f32;
const SHAFT_GLARE: f32 = 0.5_f64 as f32;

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

// The smaller of two integers.
fn up_to(i: i32, limit: i32) -> i32 {
    if i > limit {
        return limit;
    }
    i
}

fn smoothstep(edge0: f32, edge1: f32, v: f32) -> f32 {
    if edge0 == edge1 {
        if v < edge0 {
            return 0.0;
        }
        return 1.0;
    }
    let t = minf(maxf((v - edge0) / (edge1 - edge0), 0.0_f32), 1.0_f32);
    t * t * (3.0_f32 - 2.0_f32 * t)
}

// The pictures and the sun a march reads.
#[derive(Clone, Copy)]
struct ShaftPlane {
    w: i32,
    h: i32,
    sun_x: f32,
    sun_y: f32,
}

// The weight of a step at (sx, sy): 1 inside the picture, falling smoothly to 0
// across `margin` pixels at its border.
fn window(p: ShaftPlane, sx: f32, sy: f32, margin: f32) -> f32 {
    if sx < 0.0_f32 || sy < 0.0_f32 || sx >= (p.w as f32) || sy >= (p.h as f32) {
        return 0.0;
    }
    let nearest = minf(minf(sx, (p.w as f32) - sx), minf(sy, (p.h as f32) - sy));
    smoothstep(0.0_f32, margin, nearest)
}

// Rows `begin` up to `end` of the sky's share of the picture, one value for each
// block of `step` by `step` pixels.
fn sky_share(sids: &[i32], sky: i32, w: i32, h: i32, step: i32, out: &mut [f32], begin: i32, end: i32) {
    let gw = (w + step - 1) / step;
    for gy in begin..end {
        let y0 = gy * step;
        let y1 = up_to(y0 + step, h);
        for gx in 0..gw {
            let x0 = gx * step;
            let x1 = up_to(x0 + step, w);
            let mut n: i32 = 0;
            for y in y0..y1 {
                let row = (y as i64) * (w as i64);
                for x in x0..x1 {
                    if sids[(row + (x as i64)) as usize] == sky {
                        n = n + 1;
                    }
                }
            }
            out[(gy * gw + gx) as usize] = (n as f32) / (((x1 - x0) * (y1 - y0)) as f32);
        }
    }
}

// The march from the middle of block (gx, gy) toward the sun, reading the
// averaged sky bilinearly.
fn march_share(p: ShaftPlane, share: &[f32], step: i32, gx: i32, gy: i32) -> f32 {
    let gw = (p.w + step - 1) / step;
    let gh = (p.h + step - 1) / step;
    let px = ((gx * step) as f32) + (step as f32) * 0.5_f32;
    let py = ((gy * step) as f32) + (step as f32) * 0.5_f32;
    let dx = p.sun_x - px;
    let dy = p.sun_y - py;
    let len = (dx * dx + dy * dy).sqrt();
    let longest = if p.w > p.h { p.w } else { p.h };
    let shortest = if p.w < p.h { p.w } else { p.h };
    let reach = SHAFT_REACH * (longest as f32);
    let scale = minf(SHAFT_SPAN, reach / maxf(len, 0.001_f64 as f32));
    let margin = SHAFT_MARGIN * (shortest as f32);
    let inv = 1.0_f32 / (step as f32);
    let step_x = dx * scale / (SHAFT_STEPS as f32);
    let step_y = dy * scale / (SHAFT_STEPS as f32);

    let mut sky = 0.0_f32;
    let mut seen = 0.0_f32;
    let mut total = 0.0_f32;
    let mut weight = 1.0_f32;
    let mut sx = px + step_x * 0.5_f32;
    let mut sy = py + step_y * 0.5_f32;
    for _k in 0..SHAFT_STEPS {
        total = total + weight;
        let win = window(p, sx, sy, margin);
        if win > 0.0_f32 {
            let fx = maxf(sx * inv - 0.5_f32, 0.0_f32);
            let fy = maxf(sy * inv - 0.5_f32, 0.0_f32);
            let x0 = up_to(fx as i32, gw - 1);
            let y0 = up_to(fy as i32, gh - 1);
            let x1 = up_to(x0 + 1, gw - 1);
            let y1 = up_to(y0 + 1, gh - 1);
            let tx = fx - (x0 as f32);
            let ty = fy - (y0 as f32);
            let top = share[(y0 * gw + x0) as usize]
                + (share[(y0 * gw + x1) as usize] - share[(y0 * gw + x0) as usize]) * tx;
            let low = share[(y1 * gw + x0) as usize]
                + (share[(y1 * gw + x1) as usize] - share[(y1 * gw + x0) as usize]) * tx;
            seen = seen + weight * win;
            sky = sky + weight * win * (top + (low - top) * ty);
        }
        weight = weight * SHAFT_DECAY;
        sx = sx + step_x;
        sy = sy + step_y;
    }
    let near = len / (SHAFT_GLARE * (longest as f32));
    (sky / maxf(seen, SHAFT_FLOOR * total)) / (1.0_f32 + near * near)
}

fn main() {
    let mut sids: Vec<i32> = vec![0; 921600];
    for y in 0..H {
        for x in 0..W {
            let cell = ((y >> 4) as u32)
                .wrapping_mul(104729)
                .wrapping_add(((x >> 4) as u32).wrapping_mul(7919))
                .wrapping_add(0x1111);
            let mut id: i32 = 0;
            if hash32(cell) % 100 >= 55 {
                id = 1 + ((hash32(cell.wrapping_add(1)) & 7) as i32);
            }
            let i = y * W + x;
            if (hash32((i as u32).wrapping_add(0xa5a5)) & 15) == 0 {
                id = if id == 0 { 3 } else { 0 };
            }
            sids[i as usize] = id;
        }
    }

    let mut share: Vec<f32> = vec![0.0; 14400];
    sky_share(&sids, 0, W, H, STEP, &mut share, 0, GH);
    let mut share_sum: i64 = 0;
    for i in 0..14400usize {
        share_sum = share_sum + ((share[i] * 1048576.0_f32) as i64);
    }

    let mut march_sum: i64 = 0;
    let mut s: u32 = 0;
    while s < SUNS {
        let sun_x = unit(hash32(s * 2 + 1)) * 1600.0_f32 - 160.0_f32;
        let sun_y = unit(hash32(s * 2 + 2)) * 900.0_f32 - 90.0_f32;
        let p = ShaftPlane { w: W, h: H, sun_x, sun_y };
        for gy in 0..GH {
            for gx in 0..GW {
                let v = march_share(p, &share, STEP, gx, gy);
                march_sum = march_sum + ((v * 65536.0_f32) as i64);
            }
        }
        s += 1;
    }
    println!("{} {}", share_sum, march_sum);
}
