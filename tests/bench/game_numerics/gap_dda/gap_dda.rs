// Voxel ray walk that skips empty space three ways. The world is 128^3 cells in
// 8^3 sections of 16^3 (a heightfield of blocky hashed terrain plus a few
// hashed floating cells, so most of the air above the ground is whole empty
// sections). A u8 per section says empty or mixed. A u8 gap field, computed
// once before the timed loop (not timed), holds for every cell the radius,
// capped at 4, of the largest cube of empty cells centred on it.
// The timed loop walks rays from hashed points in the air. At each cell: in an
// empty section, leave the 16-box in one move; in a mixed section whose cell
// has gap >= 2, leave the (2g+1)-cube in one move; otherwise take one
// Amanatides-Woo step. Leaving a box recomputes the three exit times from the
// box faces, takes the smallest, and re-derives the cell on the two other axes
// by the floor of the point; the walk stops on a solid cell, on leaving the
// world, or after GUARD iterations.
// Stresses: data-dependent branches (three walking modes), u8 and u16 loads
// (all bounds checked), float -> int floors, a struct whose section fields are
// written and reloaded across calls.
// One line: rays that hit, the sum of the hit cell indices, the total number
// of walk iterations.
// Equivalent to gap_dda.{axle,c,cpp}.
//
// Compile with:
//   rustc -C opt-level=3 -o gap_dda_rs_o3 gap_dda.rs

const N_RAYS: u32 = 4000000;
const GUARD: i32 = 512;

const INV24: f32 = 5.9604644775390625e-8;
const NEVER: f32 = 1.0e30_f64 as f32;
const PARALLEL: f32 = 1.0e-6_f64 as f32;
const T_MAX: f32 = 400.0_f64 as f32;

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

fn ifloor(v: f32) -> i32 {
    let i = v as i32;
    if (i as f32) > v {
        return i - 1;
    }
    i
}

// The index of cell (x, y, z) in the section-major arrays: the section in the
// high bits, the cell inside it in the low twelve.
fn cell_index(x: i32, y: i32, z: i32) -> usize {
    let sec = (((y >> 4) * 8 + (z >> 4)) * 8) + (x >> 4);
    ((sec << 12) | ((y & 15) << 8) | ((z & 15) << 4) | (x & 15)) as usize
}

// The solid cells inside the box [x0, x1) x [y0, y1) x [z0, z1) from the prefix sums.
fn box_sum(pre: &[i32], x0: i32, y0: i32, z0: i32, x1: i32, y1: i32, z1: i32) -> i32 {
    pre[((y1 * 129 + z1) * 129 + x1) as usize] - pre[((y0 * 129 + z1) * 129 + x1) as usize]
        - pre[((y1 * 129 + z0) * 129 + x1) as usize]
        - pre[((y1 * 129 + z1) * 129 + x0) as usize]
        + pre[((y0 * 129 + z0) * 129 + x1) as usize]
        + pre[((y0 * 129 + z1) * 129 + x0) as usize]
        + pre[((y1 * 129 + z0) * 129 + x0) as usize]
        - pre[((y0 * 129 + z0) * 129 + x0) as usize]
}

// The section the walk is in: its number, the base of its cells and its class.
struct Cur {
    c_sec: i32,
    c_base: usize,
    c_cls: i32,
}

impl Cur {
    // Looks up the section of cell (cx, cy, cz).
    fn resolve(&mut self, classes: &[u8], cx: i32, cy: i32, cz: i32) {
        let sec = (((cy >> 4) * 8 + (cz >> 4)) * 8) + (cx >> 4);
        self.c_sec = sec;
        self.c_base = (sec as usize) << 12;
        self.c_cls = classes[sec as usize] as i32;
    }
}

struct Walker {
    classes: Vec<u8>,
    cache: Vec<u16>,
    gaps: Vec<u8>,
    steps: i64,
    cur: Cur,
}

// Walks the ray from (ox, oy, oz) along (dx, dy, dz); the index of the solid
// cell it enters, or -1.
fn walk(w: &mut Walker, ox: f32, oy: f32, oz: f32, dx: f32, dy: f32, dz: f32) -> i32 {
    let mut cx = ifloor(ox);
    let mut cy = ifloor(oy);
    let mut cz = ifloor(oz);

    let mut step_x: i32 = 1;
    let mut step_y: i32 = 1;
    let mut step_z: i32 = 1;
    let mut tdx = NEVER;
    let mut tdy = NEVER;
    let mut tdz = NEVER;
    let mut tmx = NEVER;
    let mut tmy = NEVER;
    let mut tmz = NEVER;
    if dx > PARALLEL {
        tdx = 1.0_f32 / dx;
        tmx = (((cx + 1) as f32) - ox) * tdx;
    } else if dx < -PARALLEL {
        step_x = -1;
        tdx = -1.0_f32 / dx;
        tmx = (ox - (cx as f32)) * tdx;
    }
    if dy > PARALLEL {
        tdy = 1.0_f32 / dy;
        tmy = (((cy + 1) as f32) - oy) * tdy;
    } else if dy < -PARALLEL {
        step_y = -1;
        tdy = -1.0_f32 / dy;
        tmy = (oy - (cy as f32)) * tdy;
    }
    if dz > PARALLEL {
        tdz = 1.0_f32 / dz;
        tmz = (((cz + 1) as f32) - oz) * tdz;
    } else if dz < -PARALLEL {
        step_z = -1;
        tdz = -1.0_f32 / dz;
        tmz = (oz - (cz as f32)) * tdz;
    }

    let cache = &w.cache;
    let gaps = &w.gaps;
    let mut t;
    w.cur.resolve(&w.classes, cx, cy, cz);
    let mut cls = w.cur.c_cls;
    let mut base = w.cur.c_base;
    let mut csx = cx >> 4;
    let mut csy = cy >> 4;
    let mut csz = cz >> 4;
    let mut guard: i32 = 0;
    let mut found: i32 = -1;
    while guard < GUARD {
        guard = guard + 1;

        let mut bx: i32 = 0;
        let mut lx: i32 = 0;
        let mut ly: i32 = 0;
        let mut lz: i32 = 0;
        if cls == 0 {
            bx = 16;
            lx = cx & -16;
            ly = cy & -16;
            lz = cz & -16;
        } else {
            let g = gaps[base + ((((cy & 15) << 8) | ((cz & 15) << 4) | (cx & 15)) as usize)] as i32;
            if g >= 2 {
                bx = 2 * g + 1;
                lx = cx - g;
                ly = cy - g;
                lz = cz - g;
            }
        }

        if bx > 0 {
            let mut ex = NEVER;
            let mut ey = NEVER;
            let mut ez = NEVER;
            if dx > PARALLEL {
                ex = (((lx + bx) as f32) - ox) * tdx;
            } else if dx < -PARALLEL {
                ex = (ox - (lx as f32)) * tdx;
            }
            if dy > PARALLEL {
                ey = (((ly + bx) as f32) - oy) * tdy;
            } else if dy < -PARALLEL {
                ey = (oy - (ly as f32)) * tdy;
            }
            if dz > PARALLEL {
                ez = (((lz + bx) as f32) - oz) * tdz;
            } else if dz < -PARALLEL {
                ez = (oz - (lz as f32)) * tdz;
            }
            let axis;
            if ex <= ey && ex <= ez {
                t = ex;
                axis = 0;
            } else if ey <= ez {
                t = ey;
                axis = 1;
            } else {
                t = ez;
                axis = 2;
            }
            if t > T_MAX {
                break;
            }
            if axis == 0 {
                if step_x > 0 {
                    cx = lx + bx;
                } else {
                    cx = lx - 1;
                }
            } else {
                cx = ifloor(ox + dx * t);
            }
            if axis == 1 {
                if step_y > 0 {
                    cy = ly + bx;
                } else {
                    cy = ly - 1;
                }
            } else {
                cy = ifloor(oy + dy * t);
            }
            if axis == 2 {
                if step_z > 0 {
                    cz = lz + bx;
                } else {
                    cz = lz - 1;
                }
            } else {
                cz = ifloor(oz + dz * t);
            }
            if dx > PARALLEL {
                tmx = (((cx + 1) as f32) - ox) * tdx;
            } else if dx < -PARALLEL {
                tmx = (ox - (cx as f32)) * tdx;
            }
            if dy > PARALLEL {
                tmy = (((cy + 1) as f32) - oy) * tdy;
            } else if dy < -PARALLEL {
                tmy = (oy - (cy as f32)) * tdy;
            }
            if dz > PARALLEL {
                tmz = (((cz + 1) as f32) - oz) * tdz;
            } else if dz < -PARALLEL {
                tmz = (oz - (cz as f32)) * tdz;
            }
        } else {
            if tmx < tmy && tmx < tmz {
                cx = cx + step_x;
                t = tmx;
                tmx = tmx + tdx;
            } else if tmy < tmz {
                cy = cy + step_y;
                t = tmy;
                tmy = tmy + tdy;
            } else {
                cz = cz + step_z;
                t = tmz;
                tmz = tmz + tdz;
            }
            if t > T_MAX {
                break;
            }
        }

        if cx < 0 || cx >= 128 || cy < 0 || cy >= 128 || cz < 0 || cz >= 128 {
            break;
        }
        if (cx >> 4) != csx || (cy >> 4) != csy || (cz >> 4) != csz {
            csx = cx >> 4;
            csy = cy >> 4;
            csz = cz >> 4;
            w.cur.resolve(&w.classes, cx, cy, cz);
            cls = w.cur.c_cls;
            base = w.cur.c_base;
        }

        let s = cache[base + ((((cy & 15) << 8) | ((cz & 15) << 4) | (cx & 15)) as usize)] as i32;
        if s != 0 {
            found = (cy * 128 + cz) * 128 + cx;
            break;
        }
    }
    w.steps = w.steps + (guard as i64);
    found
}

fn main() {
    // Terrain: blocky heights plus fine grain, 20 to 59 cells high.
    let mut hm: Vec<i32> = vec![0; 16384];
    for z in 0..128i32 {
        for x in 0..128i32 {
            let coarse = hash32(((x >> 3) as u32).wrapping_mul(1013).wrapping_add(((z >> 3) as u32).wrapping_mul(7919)).wrapping_add(0x1234567)) % 36;
            let fine = hash32((x as u32).wrapping_mul(65537).wrapping_add(z as u32).wrapping_add(0xabc)) % 5;
            hm[(z * 128 + x) as usize] = 20 + (coarse as i32) + (fine as i32);
        }
    }
    let mut cache: Vec<u16> = vec![0; 2097152];
    let mut classes: Vec<u8> = vec![0; 512];
    for y in 0..128i32 {
        for z in 0..128i32 {
            for x in 0..128i32 {
                let ci = cell_index(x, y, z);
                if y < hm[(z * 128 + x) as usize] {
                    cache[ci] = (1 + ((x + y + z) & 3)) as u16;
                } else if hash32((ci as u32).wrapping_add(0x51ed270b)) % 65536 < 4 {
                    cache[ci] = 9;
                }
                if cache[ci] != 0 {
                    classes[ci >> 12] = 1;
                }
            }
        }
    }

    // Prefix sums of the solid cells, then the gap field from them.
    let mut pre: Vec<i32> = vec![0; 2146689];
    for y in 1..129i32 {
        for z in 1..129i32 {
            for x in 1..129i32 {
                let mut solid: i32 = 0;
                if cache[cell_index(x - 1, y - 1, z - 1)] != 0 {
                    solid = 1;
                }
                pre[((y * 129 + z) * 129 + x) as usize] = solid
                    + pre[(((y - 1) * 129 + z) * 129 + x) as usize]
                    + pre[((y * 129 + (z - 1)) * 129 + x) as usize]
                    + pre[((y * 129 + z) * 129 + (x - 1)) as usize]
                    - pre[(((y - 1) * 129 + (z - 1)) * 129 + x) as usize]
                    - pre[(((y - 1) * 129 + z) * 129 + (x - 1)) as usize]
                    - pre[((y * 129 + (z - 1)) * 129 + (x - 1)) as usize]
                    + pre[(((y - 1) * 129 + (z - 1)) * 129 + (x - 1)) as usize];
            }
        }
    }
    let mut gaps: Vec<u8> = vec![0; 2097152];
    for y in 0..128i32 {
        for z in 0..128i32 {
            for x in 0..128i32 {
                let ci = cell_index(x, y, z);
                if cache[ci] == 0 {
                    let mut g: i32 = 0;
                    let mut more = true;
                    while more && g < 4 {
                        let n = g + 1;
                        if x - n >= 0
                            && x + n <= 127
                            && y - n >= 0
                            && y + n <= 127
                            && z - n >= 0
                            && z + n <= 127
                            && box_sum(&pre, x - n, y - n, z - n, x + n + 1, y + n + 1, z + n + 1) == 0
                        {
                            g = n;
                        } else {
                            more = false;
                        }
                    }
                    gaps[ci] = g as u8;
                }
            }
        }
    }

    let mut w = Walker { classes, cache, gaps, steps: 0, cur: Cur { c_sec: 0, c_base: 0, c_cls: 0 } };
    let mut hits: i64 = 0;
    let mut idx_sum: i64 = 0;
    let mut r: u32 = 0;
    while r < N_RAYS {
        let b = r.wrapping_mul(16);
        let x0 = (hash32(b.wrapping_add(1)) % 128) as i32;
        let z0 = (hash32(b.wrapping_add(2)) % 128) as i32;
        let mut y0 = 60 + ((hash32(b.wrapping_add(3)) % 68) as i32);
        while y0 < 127 && w.cache[cell_index(x0, y0, z0)] != 0 {
            y0 = y0 + 1;
        }
        let ox = (x0 as f32) + unit(hash32(b.wrapping_add(4)));
        let oy = (y0 as f32) + unit(hash32(b.wrapping_add(5)));
        let oz = (z0 as f32) + unit(hash32(b.wrapping_add(6)));
        let dx = unit(hash32(b.wrapping_add(7))) * 2.0_f32 - 1.0_f32;
        let dy = (unit(hash32(b.wrapping_add(8))) * 2.0_f32 - 1.0_f32) * (0.6_f64 as f32) - 0.5_f32;
        let dz = unit(hash32(b.wrapping_add(9))) * 2.0_f32 - 1.0_f32;
        let hit = walk(&mut w, ox, oy, oz, dx, dy, dz);
        if hit >= 0 {
            hits += 1;
            idx_sum += hit as i64;
        }
        r += 1;
    }
    println!("{} {} {}", hits, idx_sum, w.steps);
}
