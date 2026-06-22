// Project-Euler #3 generalised — largest prime factor by trial division.
// Equivalent to euler3_largest_prime_factor.{axle,c,cpp} — same N, same
// i64 accumulation (wrapping_add), same printed line.
//
// Compile with:
//   rustc -C opt-level=3 -o euler3_rs_o3 euler3_largest_prime_factor.rs

const N: i64 = 500000;

#[inline]
fn largest_prime_factor(n: i64) -> i64 {
    let mut m = n;
    let mut f: i64 = 1;
    let mut d: i64 = 2;
    while d * d <= m {
        while m % d == 0 {
            f = d;
            m /= d;
        }
        d += 1;
    }
    if m > 1 {
        f = m;
    }
    f
}

fn main() {
    let mut sum: i64 = 0;
    let mut n: i64 = 2;
    while n < N {
        sum = sum.wrapping_add(largest_prime_factor(n));
        n += 1;
    }
    println!("{}", sum);
}
