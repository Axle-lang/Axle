// Project-Euler #21 generalised — sum of amicable numbers below N.
// Equivalent to euler21_amicable_sum.{axle,c,cpp} — same N, same
// trial-division method (NO sieve), same i64 sum, same printed line.
//
// Compile with:
//   rustc -C opt-level=3 -o euler21_rs_o3 euler21_amicable_sum.rs

const N: i64 = 150000;

#[inline]
fn proper_divisor_sum(n: i64) -> i64 {
    let mut sum: i64 = 1;
    let mut d: i64 = 2;
    while d * d <= n {
        if n % d == 0 {
            sum += d;
            let e = n / d;
            if e != d {
                sum += e;
            }
        }
        d += 1;
    }
    sum
}

fn main() {
    let mut total: i64 = 0;
    let mut n: i64 = 2;
    while n < N {
        let m = proper_divisor_sum(n);
        if m != n {
            let back = proper_divisor_sum(m);
            if back == n {
                total = total.wrapping_add(n);
            }
        }
        n += 1;
    }
    println!("{}", total);
}
