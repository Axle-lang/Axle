// LICM micro-benchmark — equivalent to licm_hoist.axle. Same N, same
// accumulator, same printed checksum. N comes from argv: see the .axle file.
fn scale(a: i32, b: i32) -> i32 {
    let p = a * b;
    p
}

fn main() {
    let n: i64 = 100_000_000 + std::env::args().count() as i64;
    let w: i32 = 7;
    let h: i32 = 6;
    let mut sum: i64 = 0;
    let mut i: i64 = 0;
    while i < n {
        let area: i32 = scale(w, h);
        let term: i32 = w * h + (i as i32);
        sum = sum + (area as i64) + (term as i64);
        i += 1;
    }
    println!("{}", sum);
}
