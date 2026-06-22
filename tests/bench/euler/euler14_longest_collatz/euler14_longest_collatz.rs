// Project-Euler #14 generalised — longest Collatz chain under N.
// No memoization (compute-bound); the chain value is i64 (3n+1 overflows
// i32). Strict `>` keeps the smallest starter on a tie.
// Equivalent to euler14_longest_collatz.{axle,c,cpp} — same N, same kernel,
// same tie-break, same two printed lines.
//
// Compile with:
//   rustc -C opt-level=3 -o euler14_rs_o3 euler14_longest_collatz.rs

const N: i64 = 2_000_000;

#[inline]
fn collatz_length(start: i64) -> i64 {
    let mut n = start;
    let mut steps: i64 = 0;
    while n > 1 {
        if n % 2 == 0 {
            n /= 2;
        } else {
            n = 3 * n + 1;
        }
        steps += 1;
    }
    steps
}

fn main() {
    let mut best_start: i64 = 1;
    let mut best_len: i64 = 0;
    let mut s: i64 = 1;
    while s < N {
        let len = collatz_length(s);
        if len > best_len {
            best_len = len;
            best_start = s;
        }
        s += 1;
    }
    println!("{}", best_start);
    println!("{}", best_len);
}
