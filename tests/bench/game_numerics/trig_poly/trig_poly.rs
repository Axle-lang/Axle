// sin / cos / atan2 from hand-written minimax polynomials, f32 throughout.
// Cephes single-precision kernels (Cody-Waite reduction by pi/2 in three
// pieces, degree-7 sine, degree-8 cosine, degree-9 arctangent). No libm call:
// every language runs the same polynomial in the same f32 operation order.
// Per iteration: an angle in [-1000, 1000) for sin and cos, a (y, x) pair for
// atan2, all from an integer hash. Results are quantised (x 4096, truncated)
// and summed in i64. One line: sin sum, cos sum, atan2 sum.
// Equivalent to trig_poly.{axle,c,cpp}.
//
// Compile with:
//   rustc -C opt-level=3 -o trig_poly_rs_o3 trig_poly.rs

const INV24: f32 = 5.9604644775390625e-8;

const TWO_OVER_PI: f32 = 0.63661977236758134_f64 as f32;
const PIO2_1: f32 = 1.5703125_f64 as f32;
const PIO2_2: f32 = 4.837512969970703125e-4_f64 as f32;
const PIO2_3: f32 = 7.54978995489188216e-8_f64 as f32;

const SIN0: f32 = -1.9515295891e-4_f64 as f32;
const SIN1: f32 = 8.3321608736e-3_f64 as f32;
const SIN2: f32 = -1.6666654611e-1_f64 as f32;
const COS0: f32 = 2.443315711809948e-5_f64 as f32;
const COS1: f32 = -1.388731625493765e-3_f64 as f32;
const COS2: f32 = 4.166664568298827e-2_f64 as f32;

const ATAN0: f32 = 8.05374449538e-2_f64 as f32;
const ATAN1: f32 = -1.38776856032e-1_f64 as f32;
const ATAN2: f32 = 1.99777106478e-1_f64 as f32;
const ATAN3: f32 = -3.33329491539e-1_f64 as f32;
const TAN_3PI_8: f32 = 2.414213562373095_f64 as f32;
const TAN_PI_8: f32 = 0.4142135623730950_f64 as f32;
const PIO2: f32 = 1.5707963267948966_f64 as f32;
const PIO4: f32 = 0.7853981633974483_f64 as f32;
const PI: f32 = 3.141592653589793_f64 as f32;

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
fn ifloor(x: f32) -> i32 {
    let t = x as i32;
    if (t as f32) > x {
        return t - 1;
    }
    t
}

// sin(r) and cos(r) of a reduced argument |r| <= pi/4.
#[inline]
fn sin_kernel(r: f32) -> f32 {
    let z = r * r;
    (((SIN0 * z + SIN1) * z + SIN2) * z) * r + r
}

#[inline]
fn cos_kernel(r: f32) -> f32 {
    let z = r * r;
    (((COS0 * z + COS1) * z + COS2) * z) * z - 0.5_f32 * z + 1.0_f32
}

#[inline]
fn reduce(x: f32, n: i32) -> f32 {
    let fn_ = n as f32;
    ((x - fn_ * PIO2_1) - fn_ * PIO2_2) - fn_ * PIO2_3
}

#[inline]
fn sin_poly(x: f32) -> f32 {
    let n = ifloor(x * TWO_OVER_PI + 0.5_f32);
    let r = reduce(x, n);
    let q = n & 3;
    if q == 0 { return sin_kernel(r); }
    if q == 1 { return cos_kernel(r); }
    if q == 2 { return -sin_kernel(r); }
    -cos_kernel(r)
}

#[inline]
fn cos_poly(x: f32) -> f32 {
    let n = ifloor(x * TWO_OVER_PI + 0.5_f32);
    let r = reduce(x, n);
    let q = n & 3;
    if q == 0 { return cos_kernel(r); }
    if q == 1 { return -sin_kernel(r); }
    if q == 2 { return -cos_kernel(r); }
    sin_kernel(r)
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
    let n: u32 = 20000000;
    let mut sin_sum: i64 = 0;
    let mut cos_sum: i64 = 0;
    let mut atan_sum: i64 = 0;
    let mut i: u32 = 0;
    while i < n {
        let h = hash32(i.wrapping_mul(3).wrapping_add(1));
        let angle = (unit(h) * 2.0_f32 - 1.0_f32) * 1000.0_f32;
        let y = unit(hash32(i.wrapping_mul(3).wrapping_add(2))) * 2.0_f32 - 1.0_f32;
        let x = unit(hash32(i.wrapping_mul(3).wrapping_add(3))) * 2.0_f32 - 1.0_f32;
        sin_sum += (sin_poly(angle) * 4096.0_f32) as i64;
        cos_sum += (cos_poly(angle) * 4096.0_f32) as i64;
        atan_sum += (atan2_poly(y, x) * 4096.0_f32) as i64;
        i += 1;
    }
    println!("{} {} {}", sin_sum, cos_sum, atan_sum);
}
