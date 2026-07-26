// Project-Euler #34 generalised — numbers equal to the sum of the
// factorials of their own digits, scanned well past the mathematical
// bound.
// Each digit's factorial is recomputed by a small multiply loop rather
// than tabulated — that recomputation inside the digit loop is the
// measured kernel. The scan runs to 10 million, above the 7 * 9! ceiling,
// so count and sum are the complete P34 answer.
// Equivalent to euler34_digit_factorials.{axle,cpp} — same N, same
// recomputed factorial, same two printed lines (count, then sum).
//
// Compile with:
//   rustc -C opt-level=3 -o euler34_rs_o3 euler34_digit_factorials.rs

const N: i32 = 10000000;

#[inline]
fn factorial(n: i32) -> i32 {
    let mut f: i32 = 1;
    let mut i: i32 = 2;
    while i <= n {
        f *= i;
        i += 1;
    }
    f
}

#[inline]
fn digit_factorial_sum(n: i32) -> i32 {
    let mut total: i32 = 0;
    let mut x = n;
    while x > 0 {
        total += factorial(x % 10);
        x /= 10;
    }
    total
}

fn main() {
    let mut count: i64 = 0;
    let mut total: i64 = 0;
    let mut n: i32 = 3;
    while n < N {
        if digit_factorial_sum(n) == n {
            count += 1;
            total += n as i64;
        }
        n += 1;
    }
    println!("{}", count);
    println!("{}", total);
}
