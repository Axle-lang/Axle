// Project-Euler #7 generalised — the K-th prime by trial division.
// Equivalent to euler7_nth_prime.{axle,c,cpp} — same K, same algorithm,
// same printed prime.
//
// Compile with:
//   rustc -C opt-level=3 -o euler7_rs_o3 euler7_nth_prime.rs

const K: i64 = 100000;

#[inline]
fn is_prime(n: i64) -> bool {
    if n < 2 {
        return false;
    }
    if n % 2 == 0 {
        return n == 2;
    }
    let mut d: i64 = 3;
    while d * d <= n {
        if n % d == 0 {
            return false;
        }
        d += 2;
    }
    true
}

fn main() {
    let mut count: i64 = 0;
    let mut cand: i64 = 1;
    let mut prime: i64 = 2;
    while count < K {
        cand += 1;
        if is_prime(cand) {
            count += 1;
            prime = cand;
        }
    }
    println!("{}", prime);
}
