// Project-Euler #27 generalised — longest prime chain from n²+a·n+b.
// Equivalent to euler27_quadratic_primes.{axle,c,cpp} — same A, same B,
// same iteration order, same primality test, same two printed lines
// (best product, max chain length).
//
// Compile with:
//   rustc -C opt-level=3 -o euler27_rs_o3 euler27_quadratic_primes.rs

const A: i64 = 2200;
const B: i64 = 2200;

#[inline]
fn is_prime(v: i64) -> i32 {
    if v < 2 {
        return 0;
    }
    if v < 4 {
        return 1;
    }
    if v % 2 == 0 {
        return 0;
    }
    let mut d: i64 = 3;
    while d * d <= v {
        if v % d == 0 {
            return 0;
        }
        d += 2;
    }
    1
}

fn main() {
    let mut best_product: i64 = 0;
    let mut max_chain: i64 = 0;
    let mut a: i64 = -A;
    while a <= A {
        let mut b: i64 = -B;
        while b <= B {
            let mut n: i64 = 0;
            let mut len: i64 = 0;
            while is_prime(n * n + a * n + b) == 1 {
                len += 1;
                n += 1;
            }
            if len > max_chain {
                max_chain = len;
                best_product = a * b;
            }
            b += 1;
        }
        a += 1;
    }
    println!("{}", best_product);
    println!("{}", max_chain);
}
