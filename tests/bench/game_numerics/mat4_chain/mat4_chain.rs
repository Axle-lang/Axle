// 4x4 matrix multiply chains and point transforms, f32, structs passed and
// returned by value. The matrix is sixteen scalar fields (row-major,
// m<row><col>), the product a plain sum of four products per cell in a fixed
// order. Each iteration builds two rotations (cos / sin from the rational
// parameterisation c = (1-t^2)/(1+t^2), s = 2t/(1+t^2); the divisor is never
// below one) and a small translation, folds them into the running matrix
// M = M * Rx * Ry * T, then transforms a hashed point by M.
// Stresses: 64-byte struct passing and returning, long dependent f32
// multiply-add chains, a float division per rotation.
// One line: sum of the transformed points' components (x 1024, truncated)
// for x, y and z, then the final matrix trace (x 1024, truncated).
// Equivalent to mat4_chain.{axle,c,cpp}.
//
// Compile with:
//   rustc -C opt-level=3 -o mat4_chain_rs_o3 mat4_chain.rs

const N_ITER: u32 = 24000000;

const INV24: f32 = 5.9604644775390625e-8;
const C002: f32 = 0.02_f64 as f32;

#[derive(Clone, Copy)]
struct V3 {
    x: f32,
    y: f32,
    z: f32,
}

#[derive(Clone, Copy)]
struct M4 {
    m00: f32,
    m01: f32,
    m02: f32,
    m03: f32,
    m10: f32,
    m11: f32,
    m12: f32,
    m13: f32,
    m20: f32,
    m21: f32,
    m22: f32,
    m23: f32,
    m30: f32,
    m31: f32,
    m32: f32,
    m33: f32,
}

impl M4 {
    #[inline]
    fn identity() -> M4 {
        M4 {
            m00: 1.0, m01: 0.0, m02: 0.0, m03: 0.0,
            m10: 0.0, m11: 1.0, m12: 0.0, m13: 0.0,
            m20: 0.0, m21: 0.0, m22: 1.0, m23: 0.0,
            m30: 0.0, m31: 0.0, m32: 0.0, m33: 1.0,
        }
    }

    #[inline]
    fn rot_x(c: f32, s: f32) -> M4 {
        M4 {
            m00: 1.0, m01: 0.0, m02: 0.0, m03: 0.0,
            m10: 0.0, m11: c, m12: -s, m13: 0.0,
            m20: 0.0, m21: s, m22: c, m23: 0.0,
            m30: 0.0, m31: 0.0, m32: 0.0, m33: 1.0,
        }
    }

    #[inline]
    fn rot_y(c: f32, s: f32) -> M4 {
        M4 {
            m00: c, m01: 0.0, m02: s, m03: 0.0,
            m10: 0.0, m11: 1.0, m12: 0.0, m13: 0.0,
            m20: -s, m21: 0.0, m22: c, m23: 0.0,
            m30: 0.0, m31: 0.0, m32: 0.0, m33: 1.0,
        }
    }

    #[inline]
    fn translate(x: f32, y: f32, z: f32) -> M4 {
        M4 {
            m00: 1.0, m01: 0.0, m02: 0.0, m03: x,
            m10: 0.0, m11: 1.0, m12: 0.0, m13: y,
            m20: 0.0, m21: 0.0, m22: 1.0, m23: z,
            m30: 0.0, m31: 0.0, m32: 0.0, m33: 1.0,
        }
    }

    #[inline]
    fn mul(self, b: M4) -> M4 {
        M4 {
            m00: self.m00 * b.m00 + self.m01 * b.m10 + self.m02 * b.m20 + self.m03 * b.m30,
            m01: self.m00 * b.m01 + self.m01 * b.m11 + self.m02 * b.m21 + self.m03 * b.m31,
            m02: self.m00 * b.m02 + self.m01 * b.m12 + self.m02 * b.m22 + self.m03 * b.m32,
            m03: self.m00 * b.m03 + self.m01 * b.m13 + self.m02 * b.m23 + self.m03 * b.m33,
            m10: self.m10 * b.m00 + self.m11 * b.m10 + self.m12 * b.m20 + self.m13 * b.m30,
            m11: self.m10 * b.m01 + self.m11 * b.m11 + self.m12 * b.m21 + self.m13 * b.m31,
            m12: self.m10 * b.m02 + self.m11 * b.m12 + self.m12 * b.m22 + self.m13 * b.m32,
            m13: self.m10 * b.m03 + self.m11 * b.m13 + self.m12 * b.m23 + self.m13 * b.m33,
            m20: self.m20 * b.m00 + self.m21 * b.m10 + self.m22 * b.m20 + self.m23 * b.m30,
            m21: self.m20 * b.m01 + self.m21 * b.m11 + self.m22 * b.m21 + self.m23 * b.m31,
            m22: self.m20 * b.m02 + self.m21 * b.m12 + self.m22 * b.m22 + self.m23 * b.m32,
            m23: self.m20 * b.m03 + self.m21 * b.m13 + self.m22 * b.m23 + self.m23 * b.m33,
            m30: self.m30 * b.m00 + self.m31 * b.m10 + self.m32 * b.m20 + self.m33 * b.m30,
            m31: self.m30 * b.m01 + self.m31 * b.m11 + self.m32 * b.m21 + self.m33 * b.m31,
            m32: self.m30 * b.m02 + self.m31 * b.m12 + self.m32 * b.m22 + self.m33 * b.m32,
            m33: self.m30 * b.m03 + self.m31 * b.m13 + self.m32 * b.m23 + self.m33 * b.m33,
        }
    }

    #[inline]
    fn point(self, v: V3) -> V3 {
        V3 {
            x: self.m00 * v.x + self.m01 * v.y + self.m02 * v.z + self.m03,
            y: self.m10 * v.x + self.m11 * v.y + self.m12 * v.z + self.m13,
            z: self.m20 * v.x + self.m21 * v.y + self.m22 * v.z + self.m23,
        }
    }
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

fn main() {
    let mut m = M4::identity();
    let mut sx: i64 = 0;
    let mut sy: i64 = 0;
    let mut sz: i64 = 0;
    let mut i: u32 = 0;
    while i < N_ITER {
        let b = i.wrapping_mul(8);
        let t1 = unit(hash32(b + 1)) * 2.0_f32 - 1.0_f32;
        let t2 = unit(hash32(b + 2)) * 2.0_f32 - 1.0_f32;
        let i1 = 1.0_f32 / (1.0_f32 + t1 * t1);
        let i2 = 1.0_f32 / (1.0_f32 + t2 * t2);
        let rx = M4::rot_x((1.0_f32 - t1 * t1) * i1, 2.0_f32 * t1 * i1);
        let ry = M4::rot_y((1.0_f32 - t2 * t2) * i2, 2.0_f32 * t2 * i2);
        let tr = M4::translate(
            (unit(hash32(b + 3)) - 0.5_f32) * C002,
            (unit(hash32(b + 4)) - 0.5_f32) * C002,
            (unit(hash32(b + 5)) - 0.5_f32) * C002,
        );
        m = m.mul(rx).mul(ry).mul(tr);
        let p = V3 {
            x: unit(hash32(b + 6)) * 2.0_f32 - 1.0_f32,
            y: unit(hash32(b + 7)) * 2.0_f32 - 1.0_f32,
            z: unit(hash32(b + 8)) * 2.0_f32 - 1.0_f32,
        };
        let q = m.point(p);
        sx += (q.x * 1024.0_f32) as i64;
        sy += (q.y * 1024.0_f32) as i64;
        sz += (q.z * 1024.0_f32) as i64;
        i += 1;
    }
    let trace = m.m00 + m.m11 + m.m22 + m.m33;
    println!("{} {} {} {}", sx, sy, sz, (trace * 1024.0_f32) as i64);
}
