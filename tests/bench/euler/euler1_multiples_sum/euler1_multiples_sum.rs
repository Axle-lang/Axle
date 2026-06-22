// Project-Euler #1 generalised — sum of all multiples of 3 or 5 below N.
// Explicit scan over [1, N) (no arithmetic-series shortcut).
// Equivalent to euler1_multiples_sum.{axle,c,cpp} — same N, same explicit
// loop, same i64 accumulation (wrapping_add), same printed line.
//
// Compile with:
//   rustc -C opt-level=3 -o euler1_rs_o3 euler1_multiples_sum.rs

const N: i64 = 250000000;

fn main() {
    let mut sum: i64 = 0;
    let mut i: i64 = 1;
    while i < N {
        if i % 3 == 0 || i % 5 == 0 {
            sum = sum.wrapping_add(i);
        }
        i += 1;
    }
    println!("{}", sum);
}
