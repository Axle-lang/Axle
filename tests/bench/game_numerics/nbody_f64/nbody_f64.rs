// O(n^2) gravitational N-body, f64, Plummer-softened. 1024 bodies with hashed
// positions, velocities and masses; each step computes every acceleration from
// all other bodies (sqrt and a division per pair), then kicks the velocities
// and drifts the positions (semi-implicit Euler). Struct-of-arrays layout in
// heap f64 arrays.
// Stresses: f64 sqrt/div throughput, the inner loop's array loads (bounds
// checks in Axle), a `j != i` skip inside a hot loop.
// One line: the sums of the quantised x, y, z positions (x 1000, truncated)
// and the quantised kinetic energy (x 1000, truncated).
// Equivalent to nbody_f64.{axle,c,cpp}.
//
// Compile with:
//   rustc -C opt-level=3 -o nbody_f64_rs_o3 nbody_f64.rs

const N: usize = 1024;
const STEPS: i32 = 300;

const INV24: f64 = 5.9604644775390625e-8;
const DT: f64 = 0.01;
const SOFT2: f64 = 0.0025;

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
fn unit(h: u32) -> f64 {
    ((h >> 8) as f64) * INV24
}

fn main() {
    let mut x: Vec<f64> = vec![0.0; N];
    let mut y: Vec<f64> = vec![0.0; N];
    let mut z: Vec<f64> = vec![0.0; N];
    let mut vx: Vec<f64> = vec![0.0; N];
    let mut vy: Vec<f64> = vec![0.0; N];
    let mut vz: Vec<f64> = vec![0.0; N];
    let mut m: Vec<f64> = vec![0.0; N];
    let mut ax: Vec<f64> = vec![0.0; N];
    let mut ay: Vec<f64> = vec![0.0; N];
    let mut az: Vec<f64> = vec![0.0; N];

    for i in 0..N {
        let b = (i as u32) * 8;
        x[i] = (unit(hash32(b + 1)) * 2.0 - 1.0) * 10.0;
        y[i] = (unit(hash32(b + 2)) * 2.0 - 1.0) * 10.0;
        z[i] = (unit(hash32(b + 3)) * 2.0 - 1.0) * 10.0;
        vx[i] = (unit(hash32(b + 4)) * 2.0 - 1.0) * 0.5;
        vy[i] = (unit(hash32(b + 5)) * 2.0 - 1.0) * 0.5;
        vz[i] = (unit(hash32(b + 6)) * 2.0 - 1.0) * 0.5;
        m[i] = 0.5 + unit(hash32(b + 7));
    }

    for _step in 0..STEPS {
        for i in 0..N {
            let mut sx = 0.0_f64;
            let mut sy = 0.0_f64;
            let mut sz = 0.0_f64;
            let xi = x[i];
            let yi = y[i];
            let zi = z[i];
            for j in 0..N {
                if j == i {
                    continue;
                }
                let dx = x[j] - xi;
                let dy = y[j] - yi;
                let dz = z[j] - zi;
                let r2 = dx * dx + dy * dy + dz * dz + SOFT2;
                let s = m[j] / (r2 * r2.sqrt());
                sx += dx * s;
                sy += dy * s;
                sz += dz * s;
            }
            ax[i] = sx;
            ay[i] = sy;
            az[i] = sz;
        }
        for i in 0..N {
            vx[i] = vx[i] + ax[i] * DT;
            vy[i] = vy[i] + ay[i] * DT;
            vz[i] = vz[i] + az[i] * DT;
            x[i] = x[i] + vx[i] * DT;
            y[i] = y[i] + vy[i] * DT;
            z[i] = z[i] + vz[i] * DT;
        }
    }

    let mut px: i64 = 0;
    let mut py: i64 = 0;
    let mut pz: i64 = 0;
    let mut ke = 0.0_f64;
    for i in 0..N {
        px += (x[i] * 1000.0) as i64;
        py += (y[i] * 1000.0) as i64;
        pz += (z[i] * 1000.0) as i64;
        ke += 0.5 * m[i] * (vx[i] * vx[i] + vy[i] * vy[i] + vz[i] * vz[i]);
    }
    println!("{} {} {} {}", px, py, pz, (ke * 1000.0) as i64);
}
