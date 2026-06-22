// Project-Euler #12 generalised — divisor counts of triangular numbers.
// Equivalent to euler12_divisor_counts.{axle,c,cpp} — same M, same i64
// accumulation, same two printed lines (max divisor count, checksum).
//
// Compile with:
//   rustc -C opt-level=3 -o euler12_rs_o3 euler12_divisor_counts.rs

const M: i64 = 13000;

#[inline]
fn divisor_count(t: i64) -> i64 {
    let mut count: i64 = 0;
    let mut d: i64 = 1;
    while d * d <= t {
        if t % d == 0 {
            if d * d == t {
                count += 1;
            } else {
                count += 2;
            }
        }
        d += 1;
    }
    count
}

fn main() {
    let mut max_count: i64 = 0;
    let mut checksum: i64 = 0;
    let mut k: i64 = 1;
    while k <= M {
        let t: i64 = k * (k + 1) / 2;
        let c: i64 = divisor_count(t);
        checksum = checksum.wrapping_add(c);
        if c > max_count {
            max_count = c;
        }
        k += 1;
    }
    println!("{}", max_count);
    println!("{}", checksum);
}
