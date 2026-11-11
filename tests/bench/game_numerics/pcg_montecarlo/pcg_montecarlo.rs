// PCG32 (XSH-RR) driving four Monte-Carlo estimators at once, an
// integer + f64 mix: pi by the quarter-circle hit count, the integral of
// 1/(1+x^2) over [0,1] (a division per sample), the mean of z^3 for a cosine
// hemisphere sample z = sqrt(1-v) (a sqrt per sample), and a 6-bucket
// histogram of a bounded-integer draw (multiply-shift, no modulo). Three
// generator calls per iteration.
// Stresses: 64-bit multiply-add state update, 32-bit rotate by a variable
// count, u32 -> f64 conversion, f64 sqrt and division, a data-dependent
// counter, a tiny array update (bounds check in Axle).
// One line: circle hits, the quantised 1/(1+x^2) sum and z^3 sum
// (x 1000, truncated), then the six histogram counts.
// Equivalent to pcg_montecarlo.{axle,c,cpp}.
//
// Compile with:
//   rustc -C opt-level=3 -o pcg_montecarlo_rs_o3 pcg_montecarlo.rs

const N_ITER: i64 = 300000000;

const PCG_MULT: u64 = 6364136223846793005;
const PCG_INC: u64 = 1442695040888963407;
const INV32: f64 = 2.3283064365386963e-10;

struct Pcg {
    state: u64,
}

impl Pcg {
    #[inline]
    fn next(&mut self) -> u32 {
        let old = self.state;
        self.state = old.wrapping_mul(PCG_MULT).wrapping_add(PCG_INC);
        let xs = ((((old >> 18) ^ old) >> 27) & 0xFFFFFFFF) as u32;
        let rot = (old >> 59) as u32;
        (xs >> rot) | (xs << ((0u32.wrapping_sub(rot)) & 31))
    }

    #[inline]
    fn unit(&mut self) -> f64 {
        (self.next() as f64) * INV32
    }
}

fn main() {
    let mut g = Pcg { state: 0x853c49e6748fea9b };
    let mut hist: Vec<i64> = vec![0; 6];
    let mut inside: i64 = 0;
    let mut sum_f = 0.0_f64;
    let mut sum_z3 = 0.0_f64;

    let mut i: i64 = 0;
    while i < N_ITER {
        let u = g.unit();
        let v = g.unit();
        if u * u + v * v < 1.0 {
            inside += 1;
        }
        sum_f += 1.0 / (1.0 + u * u);
        let z = (1.0 - v).sqrt();
        sum_z3 += z * z * z;
        let d = g.next();
        let bucket = (((d as u64) * 6) >> 32) as usize;
        hist[bucket] += 1;
        i += 1;
    }
    println!(
        "{} {} {} {} {} {} {} {} {}",
        inside,
        (sum_f * 1000.0) as i64,
        (sum_z3 * 1000.0) as i64,
        hist[0],
        hist[1],
        hist[2],
        hist[3],
        hist[4],
        hist[5]
    );
}
