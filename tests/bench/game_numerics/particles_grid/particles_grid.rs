// A particle integrator with sphere-sphere collisions found through a uniform
// grid. 20000 equal spheres of radius 0.5 fall inside a 32^3 box with
// bouncing walls. Each step: semi-implicit Euler (velocity first, then
// position), wall clamps with restitution, a counting-sort rebuild of the
// 32^3 cell grid (clear, count, prefix sum, scatter), then a pass over every
// particle's 3 x 3 x 3 cell neighbourhood that resolves each overlapping pair
// once (j > i) with a positional push and an impulse along the contact normal.
// Positions and velocities are flat f32 arrays (x, y, z interleaved).
// Stresses: integer array churn (counting sort), gather loads through the
// sorted index list, a sqrt and a division per contact, store-to-load chains
// on particles that touch several neighbours, branchy neighbour loops.
// One line: contact count, then the sums of the quantised final positions
// (x 256, truncated) for x, y, z, then the quantised kinetic energy (x 64).
// Equivalent to particles_grid.{axle,c,cpp}.
//
// Compile with:
//   rustc -C opt-level=3 -o particles_grid_rs_o3 particles_grid.rs

const N: i32 = 20000;
const STEPS: i32 = 150;
const GRID: i32 = 32;
const CELLS: i32 = 32768;

const INV24: f32 = 5.9604644775390625e-8;
const RADIUS: f32 = 0.5;
const DIAM: f32 = 1.0;
const DIAM2: f32 = 1.0;
const BOX: f32 = 32.0;
const DT: f32 = 0.008333333333333333_f64 as f32;
const GRAV: f32 = 9.8_f64 as f32;
const WALL_E: f32 = 0.6_f64 as f32;
const PAIR_E: f32 = 0.5;
const EPS_D2: f32 = 1.0e-12_f64 as f32;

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
fn clampi(v: i32, lo: i32, hi: i32) -> i32 {
    if v < lo {
        return lo;
    }
    if v > hi {
        return hi;
    }
    v
}

fn main() {
    let mut pos: Vec<f32> = vec![0.0; (N * 3) as usize];
    let mut vel: Vec<f32> = vec![0.0; (N * 3) as usize];
    let mut cell_of: Vec<i32> = vec![0; N as usize];
    let mut start: Vec<i32> = vec![0; (CELLS + 1) as usize];
    let mut cursor: Vec<i32> = vec![0; CELLS as usize];
    let mut items: Vec<i32> = vec![0; N as usize];

    for i in 0..N {
        for k in 0..3 {
            let h = (i * 6 + k) as u32;
            pos[(i * 3 + k) as usize] = RADIUS + unit(hash32(h)) * (BOX - DIAM);
            vel[(i * 3 + k) as usize] = (unit(hash32(h + 3)) * 2.0_f32 - 1.0_f32) * 3.0_f32;
        }
    }

    let mut contacts: i64 = 0;
    for _step in 0..STEPS {
        // Semi-implicit Euler and wall bounces.
        for i in 0..N {
            vel[(i * 3 + 1) as usize] = vel[(i * 3 + 1) as usize] - GRAV * DT;
            for k in 0..3 {
                let a = (i * 3 + k) as usize;
                pos[a] = pos[a] + vel[a] * DT;
                if pos[a] < RADIUS {
                    pos[a] = RADIUS;
                    vel[a] = -vel[a] * WALL_E;
                } else if pos[a] > BOX - RADIUS {
                    pos[a] = BOX - RADIUS;
                    vel[a] = -vel[a] * WALL_E;
                }
            }
        }

        // Counting sort of the particles into the cell grid.
        for c in 0..=CELLS {
            start[c as usize] = 0;
        }
        for i in 0..N {
            let cx = clampi(pos[(i * 3 + 0) as usize] as i32, 0, GRID - 1);
            let cy = clampi(pos[(i * 3 + 1) as usize] as i32, 0, GRID - 1);
            let cz = clampi(pos[(i * 3 + 2) as usize] as i32, 0, GRID - 1);
            let c = (cz << 10) | (cy << 5) | cx;
            cell_of[i as usize] = c;
            start[(c + 1) as usize] += 1;
        }
        for c in 0..CELLS {
            start[(c + 1) as usize] += start[c as usize];
            cursor[c as usize] = start[c as usize];
        }
        for i in 0..N {
            let c = cell_of[i as usize] as usize;
            items[cursor[c] as usize] = i;
            cursor[c] += 1;
        }

        // Pair resolution over the 3 x 3 x 3 neighbourhood.
        for i in 0..N {
            let c = cell_of[i as usize];
            let cz = c >> 10;
            let cy = (c >> 5) & 31;
            let cx = c & 31;
            for oz in -1..=1 {
                let nz = cz + oz;
                if nz < 0 || nz >= GRID {
                    continue;
                }
                for oy in -1..=1 {
                    let ny = cy + oy;
                    if ny < 0 || ny >= GRID {
                        continue;
                    }
                    for ox in -1..=1 {
                        let nx = cx + ox;
                        if nx < 0 || nx >= GRID {
                            continue;
                        }
                        let nc = ((nz << 10) | (ny << 5) | nx) as usize;
                        for s in start[nc]..start[nc + 1] {
                            let j = items[s as usize];
                            if j <= i {
                                continue;
                            }
                            let (iu, ju) = ((i * 3) as usize, (j * 3) as usize);
                            let dx = pos[ju + 0] - pos[iu + 0];
                            let dy = pos[ju + 1] - pos[iu + 1];
                            let dz = pos[ju + 2] - pos[iu + 2];
                            let d2 = dx * dx + dy * dy + dz * dz;
                            if d2 >= DIAM2 || d2 < EPS_D2 {
                                continue;
                            }
                            let dist = d2.sqrt();
                            let inv = 1.0_f32 / dist;
                            let ux = dx * inv;
                            let uy = dy * inv;
                            let uz = dz * inv;
                            let push = (DIAM - dist) * 0.5_f32;
                            pos[iu + 0] -= ux * push;
                            pos[iu + 1] -= uy * push;
                            pos[iu + 2] -= uz * push;
                            pos[ju + 0] += ux * push;
                            pos[ju + 1] += uy * push;
                            pos[ju + 2] += uz * push;
                            let vn = (vel[ju + 0] - vel[iu + 0]) * ux
                                + (vel[ju + 1] - vel[iu + 1]) * uy
                                + (vel[ju + 2] - vel[iu + 2]) * uz;
                            if vn < 0.0_f32 {
                                let imp = -(1.0_f32 + PAIR_E) * vn * 0.5_f32;
                                vel[iu + 0] -= imp * ux;
                                vel[iu + 1] -= imp * uy;
                                vel[iu + 2] -= imp * uz;
                                vel[ju + 0] += imp * ux;
                                vel[ju + 1] += imp * uy;
                                vel[ju + 2] += imp * uz;
                            }
                            contacts += 1;
                        }
                    }
                }
            }
        }
    }

    let mut sx: i64 = 0;
    let mut sy: i64 = 0;
    let mut sz: i64 = 0;
    let mut energy = 0.0_f32;
    for i in 0..(N as usize) {
        sx += (pos[i * 3 + 0] * 256.0_f32) as i64;
        sy += (pos[i * 3 + 1] * 256.0_f32) as i64;
        sz += (pos[i * 3 + 2] * 256.0_f32) as i64;
        energy += vel[i * 3 + 0] * vel[i * 3 + 0]
            + vel[i * 3 + 1] * vel[i * 3 + 1]
            + vel[i * 3 + 2] * vel[i * 3 + 2];
    }
    println!("{} {} {} {} {}", contacts, sx, sy, sz, (energy * 64.0_f32) as i64);
}
