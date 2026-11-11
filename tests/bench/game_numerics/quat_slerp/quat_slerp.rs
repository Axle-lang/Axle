// Quaternion slerp and nlerp chains with renormalisation, f32.
// One chain folds a hashed unit quaternion into the running orientation with
// slerp (shortest arc; the half-angle comes from a polynomial atan2 of
// sqrt(1 - d^2) and d, sin() from a degree-13 Taylor polynomial, both written
// out here; near-parallel pairs fall back to nlerp), a second chain does the
// same with nlerp alone. Every renormalisation is a sqrt and a guarded
// divide.
// Stresses: a 16-byte struct passed and returned by value, sqrt and division
// latency, a data-dependent branch between slerp and nlerp, polynomial
// evaluation.
// One line: sums of the quantised x, y, z components (x 1024, truncated) of
// the slerp chain, then of the x component of the nlerp chain.
// Equivalent to quat_slerp.{axle,c,cpp}.
//
// Compile with:
//   rustc -C opt-level=3 -o quat_slerp_rs_o3 quat_slerp.rs

const N_ITER: u32 = 12000000;

const INV24: f32 = 5.9604644775390625e-8;

const S1: f32 = -0.16666666666666666_f64 as f32;
const S2: f32 = 0.008333333333333333_f64 as f32;
const S3: f32 = -1.984126984126984e-4_f64 as f32;
const S4: f32 = 2.7557319223985893e-6_f64 as f32;
const S5: f32 = -2.505210838544172e-8_f64 as f32;
const S6: f32 = 1.6059043836821613e-10_f64 as f32;

const ATAN0: f32 = 8.05374449538e-2_f64 as f32;
const ATAN1: f32 = -1.38776856032e-1_f64 as f32;
const ATAN2: f32 = 1.99777106478e-1_f64 as f32;
const ATAN3: f32 = -3.33329491539e-1_f64 as f32;
const TAN_3PI_8: f32 = 2.414213562373095_f64 as f32;
const TAN_PI_8: f32 = 0.4142135623730950_f64 as f32;
const PIO2: f32 = 1.5707963267948966_f64 as f32;
const PIO4: f32 = 0.7853981633974483_f64 as f32;
const PI: f32 = 3.141592653589793_f64 as f32;

const EPS_LEN2: f32 = 1.0e-12_f64 as f32;
const EPS_SIN: f32 = 1.0e-6_f64 as f32;
const PARALLEL: f32 = 0.9995_f64 as f32;

#[derive(Clone, Copy)]
struct Quat {
    x: f32,
    y: f32,
    z: f32,
    w: f32,
}

impl Quat {
    #[inline]
    fn dot(self, b: Quat) -> f32 {
        self.x * b.x + self.y * b.y + self.z * b.z + self.w * b.w
    }

    #[inline]
    fn scale(self, s: f32) -> Quat {
        Quat { x: self.x * s, y: self.y * s, z: self.z * s, w: self.w * s }
    }

    #[inline]
    fn plus(self, b: Quat) -> Quat {
        Quat { x: self.x + b.x, y: self.y + b.y, z: self.z + b.z, w: self.w + b.w }
    }

    #[inline]
    fn normalize(self) -> Quat {
        let len2 = self.dot(self);
        if len2 < EPS_LEN2 {
            return Quat { x: 0.0, y: 0.0, z: 0.0, w: 1.0 };
        }
        let inv = 1.0_f32 / len2.sqrt();
        self.scale(inv)
    }

    #[inline]
    fn nlerp(self, b: Quat, t: f32) -> Quat {
        let d = self.dot(b);
        let bb = if d < 0.0_f32 { b.scale(-1.0) } else { b };
        self.scale(1.0_f32 - t).plus(bb.scale(t)).normalize()
    }

    #[inline]
    fn slerp(self, b: Quat, t: f32) -> Quat {
        let mut d = self.dot(b);
        let mut bb = b;
        if d < 0.0_f32 {
            bb = b.scale(-1.0);
            d = -d;
        }
        if d > PARALLEL {
            return self.nlerp(bb, t);
        }
        let s2 = 1.0_f32 - d * d;
        let sn = if s2 > 0.0_f32 { s2.sqrt() } else { 0.0_f32 };
        let theta = atan2_poly(sn, d);
        let s = sin_taylor(theta);
        if s < EPS_SIN {
            return self.nlerp(bb, t);
        }
        let inv = 1.0_f32 / s;
        let w1 = sin_taylor((1.0_f32 - t) * theta) * inv;
        let w2 = sin_taylor(t * theta) * inv;
        self.scale(w1).plus(bb.scale(w2)).normalize()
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

#[inline]
fn sin_taylor(x: f32) -> f32 {
    let z = x * x;
    x * (1.0_f32 + z * (S1 + z * (S2 + z * (S3 + z * (S4 + z * (S5 + z * S6))))))
}

#[inline]
fn atan_poly(x: f32) -> f32 {
    let neg = x < 0.0_f32;
    let mut a = if neg { -x } else { x };
    let mut base = 0.0_f32;
    if a > TAN_3PI_8 {
        base = PIO2;
        a = -(1.0_f32 / a);
    } else if a > TAN_PI_8 {
        base = PIO4;
        a = (a - 1.0_f32) / (a + 1.0_f32);
    }
    let z = a * a;
    let p = ((((ATAN0 * z + ATAN1) * z + ATAN2) * z + ATAN3) * z) * a + a;
    let r = base + p;
    if neg { -r } else { r }
}

#[inline]
fn atan2_poly(y: f32, x: f32) -> f32 {
    if x == 0.0_f32 {
        if y > 0.0_f32 { return PIO2; }
        if y < 0.0_f32 { return -PIO2; }
        return 0.0;
    }
    let a = atan_poly(y / x);
    if x < 0.0_f32 {
        if y >= 0.0_f32 { return a + PI; }
        return a - PI;
    }
    a
}

fn main() {
    let mut qs = Quat { x: 0.0, y: 0.0, z: 0.0, w: 1.0 };
    let mut qn = Quat { x: 0.0, y: 0.0, z: 0.0, w: 1.0 };
    let mut sx: i64 = 0;
    let mut sy: i64 = 0;
    let mut sz: i64 = 0;
    let mut nx: i64 = 0;
    let mut i: u32 = 0;
    while i < N_ITER {
        let b = i.wrapping_mul(8);
        let r = Quat {
            x: unit(hash32(b + 1)) * 2.0_f32 - 1.0_f32,
            y: unit(hash32(b + 2)) * 2.0_f32 - 1.0_f32,
            z: unit(hash32(b + 3)) * 2.0_f32 - 1.0_f32,
            w: unit(hash32(b + 4)) * 2.0_f32 - 1.0_f32,
        }
        .normalize();
        let t = unit(hash32(b + 5));
        qs = qs.slerp(r, t);
        qn = qn.nlerp(r, t);
        sx += (qs.x * 1024.0_f32) as i64;
        sy += (qs.y * 1024.0_f32) as i64;
        sz += (qs.z * 1024.0_f32) as i64;
        nx += (qn.x * 1024.0_f32) as i64;
        i += 1;
    }
    println!("{} {} {} {}", sx, sy, sz, nx);
}
