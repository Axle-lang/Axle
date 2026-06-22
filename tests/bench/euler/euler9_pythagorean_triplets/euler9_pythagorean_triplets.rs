// Project-Euler #9 generalised — Pythagorean triplets by brute force.
// Genuine O(N^2) double loop; `c` recovered via an isqrt implemented
// identically across all four languages (no libm), verified with
// c*c == a*a + b*b.
// Equivalent to euler9_pythagorean_triplets.{axle,c,cpp} — same N, same
// nested-loop structure, same i64 accumulation (wrapping_add), same line.
//
// Compile with:
//   rustc -C opt-level=3 -o euler9_rs_o3 euler9_pythagorean_triplets.rs

const N: i64 = 3200;

#[inline]
fn isqrt(n: i64) -> i64 {
    if n < 2 {
        return n;
    }
    let mut x = n;
    let mut y = (x + 1) / 2;
    while y < x {
        x = y;
        y = (x + n / x) / 2;
    }
    x
}

fn main() {
    let mut checksum: i64 = 0;
    let mut a: i64 = 1;
    while a < N {
        let mut b: i64 = a + 1;
        while b < N {
            let c2 = a * a + b * b;
            let c = isqrt(c2);
            if c * c == c2 && b < c && a + b + c < N {
                checksum = checksum.wrapping_add(a * b * c);
            }
            b += 1;
        }
        a += 1;
    }
    println!("{}", checksum);
}
