// Voxel DDA ray march (Amanatides & Woo) through a 64^3 grid of u8 cells.
// The grid is filled from an integer hash (about 4% solid cells). Each ray
// has a hashed origin inside the grid and a hashed unit direction; the march
// steps cell by cell along the axis with the smallest tMax, stops on a solid
// cell, on leaving the grid, or after MAX_STEPS. A direction component of
// exactly zero uses a huge reciprocal instead of dividing by zero.
// One line: hits, sum of hit distances (x 256, truncated), total steps.
// Equivalent to voxel_dda.{axle,c,cpp}.
//
// Compile with:
//   rustc -C opt-level=3 -o voxel_dda_rs_o3 voxel_dda.rs

const G: i32 = 64;
const MAX_STEPS: i32 = 192;
const N_RAYS: u32 = 6000000;

const INV24: f32 = 5.9604644775390625e-8;
const BIG: f32 = 1.0e30_f64 as f32;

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

fn main() {
    let mut grid: Vec<u8> = vec![0; 262144];
    for i in 0..262144usize {
        let h = hash32((i as u32).wrapping_add(0x9e3779b9));
        if h % 100 < 4 {
            grid[i] = 1;
        }
    }

    let mut hits: i64 = 0;
    let mut dist_sum: i64 = 0;
    let mut steps_total: i64 = 0;
    let mut r: u32 = 0;
    while r < N_RAYS {
        let b = r.wrapping_mul(8);
        let ox = unit(hash32(b.wrapping_add(1))) * 64.0_f32;
        let oy = unit(hash32(b.wrapping_add(2))) * 64.0_f32;
        let oz = unit(hash32(b.wrapping_add(3))) * 64.0_f32;
        let mut dx = unit(hash32(b.wrapping_add(4))) * 2.0_f32 - 1.0_f32;
        let mut dy = unit(hash32(b.wrapping_add(5))) * 2.0_f32 - 1.0_f32;
        let mut dz = unit(hash32(b.wrapping_add(6))) * 2.0_f32 - 1.0_f32;
        let len2 = dx * dx + dy * dy + dz * dz;
        if len2 < 1.0e-6_f64 as f32 {
            dx = 1.0;
            dy = 0.0;
            dz = 0.0;
        } else {
            let inv = 1.0_f32 / len2.sqrt();
            dx = dx * inv;
            dy = dy * inv;
            dz = dz * inv;
        }

        let mut ix = ox as i32;
        let mut iy = oy as i32;
        let mut iz = oz as i32;
        let sx: i32 = if dx > 0.0_f32 { 1 } else { -1 };
        let sy: i32 = if dy > 0.0_f32 { 1 } else { -1 };
        let sz: i32 = if dz > 0.0_f32 { 1 } else { -1 };
        let rx = if dx == 0.0_f32 { BIG } else { 1.0_f32 / dx };
        let ry = if dy == 0.0_f32 { BIG } else { 1.0_f32 / dy };
        let rz = if dz == 0.0_f32 { BIG } else { 1.0_f32 / dz };
        let tdx = if rx < 0.0_f32 { -rx } else { rx };
        let tdy = if ry < 0.0_f32 { -ry } else { ry };
        let tdz = if rz < 0.0_f32 { -rz } else { rz };
        let nx = if sx > 0 { ix + 1 } else { ix };
        let ny = if sy > 0 { iy + 1 } else { iy };
        let nz = if sz > 0 { iz + 1 } else { iz };
        let mut tmx = if dx == 0.0_f32 { BIG } else { ((nx as f32) - ox) * rx };
        let mut tmy = if dy == 0.0_f32 { BIG } else { ((ny as f32) - oy) * ry };
        let mut tmz = if dz == 0.0_f32 { BIG } else { ((nz as f32) - oz) * rz };

        let mut t = 0.0_f32;
        let mut hit = false;
        let mut s = 0;
        while s < MAX_STEPS {
            steps_total += 1;
            if grid[((iz * G + iy) * G + ix) as usize] != 0 {
                hit = true;
                break;
            }
            if tmx < tmy {
                if tmx < tmz {
                    ix += sx;
                    t = tmx;
                    tmx += tdx;
                } else {
                    iz += sz;
                    t = tmz;
                    tmz += tdz;
                }
            } else {
                if tmy < tmz {
                    iy += sy;
                    t = tmy;
                    tmy += tdy;
                } else {
                    iz += sz;
                    t = tmz;
                    tmz += tdz;
                }
            }
            if ix < 0 || ix >= G || iy < 0 || iy >= G || iz < 0 || iz >= G {
                break;
            }
            s += 1;
        }
        if hit {
            hits += 1;
            dist_sum += (t * 256.0_f32) as i64;
        }
        r += 1;
    }
    println!("{} {} {}", hits, dist_sum, steps_total);
}
