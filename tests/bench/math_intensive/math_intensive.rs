// Math kernel — equivalent to math_intensive.axle / math_intensive.cpp.
// Same N, same accumulators, same output lines.

const N: usize = 4_000_000;

fn main() {
    let mut trig_sum: f64 = 0.0;
    let mut exp_sum: f64 = 0.0;
    let mut mix_sum: f64 = 0.0;
    for i in 0..N {
        let x: f64 = ((i + 1) as f64) * 0.0001;
        let s = x.sin();
        let c = x.cos();
        let t = (x * 0.5).tan();
        trig_sum += s * c + t * 0.001;

        let lg = (x + 1.0).ln();
        let ex = (-x * 0.001).exp();
        exp_sum += lg + ex;

        let sq = (x + 1.0).sqrt();
        let cb = (x + 1.0).cbrt();
        let h = s.hypot(c);
        let a2 = s.atan2(c);
        mix_sum += sq - cb + h + a2;
    }

    println!("{}", (trig_sum * 1e9) as i64);
    println!("{}", (exp_sum * 1e9) as i64);
    println!("{}", (mix_sum * 1e9) as i64);

    println!("{}", (1.0_f64.sin() * 1e15) as i64);
    println!("{}", (1.5_f64.cos() * 1e15) as i64);
    println!("{}", (0.5_f64.tan() * 1e15) as i64);
    println!("{}", (2.0_f64.sqrt() * 1e15) as i64);
    println!("{}", (27.0_f64.cbrt() * 1e15) as i64);
    println!("{}", (1.0_f64.exp() * 1e15) as i64);
    println!("{}", (2.0_f64.ln() * 1e15) as i64);
    println!("{}", (1000.0_f64.log10() * 1e15) as i64);
    println!("{}", (3.0_f64.hypot(4.0) * 1e15) as i64);
    println!("{}", (1.0_f64.atan2(1.0) * 1e15) as i64);

    let mut int_sum: i64 = 0;
    for i in 0..N {
        let a: i64 = i as i64 - 2_000_000;
        let b: i64 = (i as i64) * 3 - 5_000_000;
        int_sum += if a < 0 { -a } else { a };
        int_sum += a.min(b);
        int_sum += a.max(b);
        let af = a as f64;
        // sign(a) with the Axle convention: 0 → 0, +x → 1, -x → -1, NaN → NaN.
        let s = if af != af {
            af
        } else if af > 0.0 {
            1.0
        } else if af < 0.0 {
            -1.0
        } else {
            0.0
        };
        int_sum += s as i64;
    }
    println!("{}", int_sum);

    let mut round_sum: i64 = 0;
    for i in 0..1_000_000 {
        let x: f64 = (i as f64 - 500_000.0) * 0.001;
        round_sum += x.floor() as i64;
        round_sum += x.ceil() as i64;
        round_sum += x.trunc() as i64;
        round_sum += x.round() as i64;
    }
    println!("{}", round_sum);

    // Classification sweep removed for parity with the Axle impl —
    // see comment in math_intensive.axle.

    println!("Done!");
}
