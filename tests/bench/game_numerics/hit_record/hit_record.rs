// A hot function that returns a large record by value. `Hit` has 18 fields (a
// flag, the distance, three cell coordinates, a face, a 3-float normal, four
// ints, a float, an int and a 3-float vector: 72 bytes). `probe` shoots a ray
// at an axis-aligned unit grid: three guarded reciprocals, the nearest of the
// three plane crossings, and every field of the record filled from it. The
// caller `plain` stores the whole record into the `last` slot of the tracer
// (a field of long-lived state, as a worker does with the hit it just made)
// and the loop then accumulates from four of its fields. Neither function is
// marked inline or noinline. Each hashed ray is probed twice (the ray and its
// coordinate-rotated twin), so `plain` has two call sites and a compiler cannot just
// fold the one call into the loop.
// Stresses: the aggregate return convention, the copy of a 72-byte record into
// a field, store-to-load forwarding of the fields read back, a mutating
// function on shared state (three cell stores and a counter per call).
// One line: hits, sum of hit distances (x 256, truncated), sum of the x
// coordinates of the hits, sum of their faces, sum of their colours.
// Equivalent to hit_record.{axle,c,cpp}.
//
// Compile with:
//   rustc -C opt-level=3 -o hit_record_rs_o3 hit_record.rs

const N_RAYS: u32 = 12000000;

const INV24: f32 = 5.9604644775390625e-8;
const NEVER: f32 = 1.0e30_f64 as f32;
const PARALLEL: f32 = 1.0e-6_f64 as f32;
const T_MAX: f32 = 0.75_f64 as f32;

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

#[derive(Clone, Copy)]
struct Vec3 {
    x: f32,
    y: f32,
    z: f32,
}

#[derive(Clone, Copy)]
struct Hit {
    hit: bool,
    t: f32,
    x: i32,
    y: i32,
    z: i32,
    face: i32,
    nx: f32,
    ny: f32,
    nz: f32,
    state: i32,
    kind: i32,
    color: i32,
    fluid: i32,
    top: f32,
    emit: i32,
    tr: Vec3,
}

struct Tracer {
    ax: i32,
    ay: i32,
    az: i32,
    cx: i32,
    cy: i32,
    cz: i32,
    calls: i64,
    last: Hit,
}

// The first plane crossing of the ray from (ox, oy, oz) along (dx, dy, dz)
// through the unit grid anchored at (ax, ay, az), as a record.
fn probe(this: &mut Tracer, ox: f32, oy: f32, oz: f32, dx: f32, dy: f32, dz: f32) -> Hit {
    let ax = this.ax;
    let ay = this.ay;
    let az = this.az;
    let cx = ax + ifloor(ox);
    let cy = ay + ifloor(oy);
    let cz = az + ifloor(oz);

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
        tmx = (((cx + 1 - ax) as f32) - ox) * tdx;
    } else if dx < -PARALLEL {
        step_x = -1;
        tdx = -1.0_f32 / dx;
        tmx = (ox - ((cx - ax) as f32)) * tdx;
    }
    if dy > PARALLEL {
        tdy = 1.0_f32 / dy;
        tmy = (((cy + 1 - ay) as f32) - oy) * tdy;
    } else if dy < -PARALLEL {
        step_y = -1;
        tdy = -1.0_f32 / dy;
        tmy = (oy - ((cy - ay) as f32)) * tdy;
    }
    if dz > PARALLEL {
        tdz = 1.0_f32 / dz;
        tmz = (((cz + 1 - az) as f32) - oz) * tdz;
    } else if dz < -PARALLEL {
        step_z = -1;
        tdz = -1.0_f32 / dz;
        tmz = (oz - ((cz - az) as f32)) * tdz;
    }

    let mut t = tmx;
    let mut x = cx;
    let mut y = cy;
    let mut z = cz;
    let face: i32;
    let mut nx = 0.0_f32;
    let mut ny = 0.0_f32;
    let mut nz = 0.0_f32;
    if tmx <= tmy && tmx <= tmz {
        x = cx + step_x;
        face = if step_x > 0 { 5 } else { 4 };
        nx = if step_x > 0 { -1.0_f32 } else { 1.0_f32 };
    } else if tmy <= tmz {
        t = tmy;
        y = cy + step_y;
        face = if step_y > 0 { 0 } else { 1 };
        ny = if step_y > 0 { -1.0_f32 } else { 1.0_f32 };
    } else {
        t = tmz;
        z = cz + step_z;
        face = if step_z > 0 { 3 } else { 2 };
        nz = if step_z > 0 { -1.0_f32 } else { 1.0_f32 };
    }

    let state = (x * 31 + y * 17 + z * 7) & 1023;
    let kind = state & 7;
    this.cx = cx;
    this.cy = cy;
    this.cz = cz;
    this.calls = this.calls + 1;
    Hit {
        hit: t <= T_MAX,
        t,
        x,
        y,
        z,
        face,
        nx,
        ny,
        nz,
        state,
        kind,
        color: state * 66051 + 255,
        fluid: (state >> 3) & 1,
        top: 1.0_f32 - t * 0.125_f32,
        emit: (state >> 6) & 15,
        tr: Vec3 {
            x: 1.0_f32 - t * (0.05_f64 as f32),
            y: 1.0_f32 - t * (0.1_f64 as f32),
            z: 1.0_f32 - t * (0.2_f64 as f32),
        },
    }
}

// Probes the ray, keeps the whole record in `last` and answers whether it hit.
fn plain(this: &mut Tracer, ox: f32, oy: f32, oz: f32, dx: f32, dy: f32, dz: f32) -> bool {
    let res = probe(this, ox, oy, oz, dx, dy, dz);
    this.last = res;
    res.hit
}

fn main() {
    let mut tr = Tracer {
        ax: 3,
        ay: -5,
        az: 11,
        cx: 0,
        cy: 0,
        cz: 0,
        calls: 0,
        last: Hit {
            hit: false,
            t: 0.0,
            x: 0,
            y: 0,
            z: 0,
            face: 1,
            nx: 0.0,
            ny: 1.0,
            nz: 0.0,
            state: 0,
            kind: 0,
            color: 0,
            fluid: 0,
            top: 1.0,
            emit: 0,
            tr: Vec3 { x: 1.0, y: 1.0, z: 1.0 },
        },
    };
    let mut hits: i64 = 0;
    let mut sum_t: i64 = 0;
    let mut sum_x: i64 = 0;
    let mut sum_face: i64 = 0;
    let mut sum_color: i64 = 0;
    let mut r: u32 = 0;
    while r < N_RAYS {
        let b = r.wrapping_mul(8);
        let ox = unit(hash32(b.wrapping_add(1))) * 64.0_f32;
        let oy = unit(hash32(b.wrapping_add(2))) * 64.0_f32;
        let oz = unit(hash32(b.wrapping_add(3))) * 64.0_f32;
        let dx = unit(hash32(b.wrapping_add(4))) * 2.0_f32 - 1.0_f32;
        let dy = unit(hash32(b.wrapping_add(5))) * 2.0_f32 - 1.0_f32;
        let dz = unit(hash32(b.wrapping_add(6))) * 2.0_f32 - 1.0_f32;
        if plain(&mut tr, ox, oy, oz, dx, dy, dz) {
            hits += 1;
            sum_t += (tr.last.t * 256.0_f32) as i64;
            sum_x += tr.last.x as i64;
            sum_face += tr.last.face as i64;
            sum_color += tr.last.color as i64;
        }
        if plain(&mut tr, oz, ox, oy, dz, dx, dy) {
            hits += 1;
            sum_t += (tr.last.t * 256.0_f32) as i64;
            sum_x += tr.last.x as i64;
            sum_face += tr.last.face as i64;
            sum_color += tr.last.color as i64;
        }
        r += 1;
    }
    println!("{} {} {} {} {}", hits, sum_t, sum_x, sum_face, sum_color);
}
