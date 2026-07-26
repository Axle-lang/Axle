// Project-Euler #26 generalised — longest recurring cycle in 1/d.
// The cycle length is the multiplicative order of 10 mod d after every
// factor of 2 and 5 is stripped, found by iterating r = (r * 10) % d
// until r returns to 1 — a serial chain of variable-divisor modulos that
// no compiler can strength-reduce. Strict `>` keeps the smallest d on a
// tie. Prints the best d, then its cycle length.
// Equivalent to euler26_reciprocal_cycles.{axle,cpp} — same N, same
// factor-stripping, same order loop, same tie-break, same two lines.
//
// Compile with:
//   rustc -C opt-level=3 -o euler26_rs_o3 euler26_reciprocal_cycles.rs

const N: i32 = 12000;

#[inline]
fn cycle_length(d_orig: i32) -> i32 {
    let mut d = d_orig;
    while d % 2 == 0 {
        d /= 2;
    }
    while d % 5 == 0 {
        d /= 5;
    }
    if d == 1 {
        return 0;
    }
    let mut r: i32 = 10 % d;
    let mut k: i32 = 1;
    while r != 1 {
        r = (r * 10) % d;
        k += 1;
    }
    k
}

fn main() {
    let mut best_d: i32 = 0;
    let mut best_len: i32 = 0;
    let mut d: i32 = 2;
    while d < N {
        let len = cycle_length(d);
        if len > best_len {
            best_len = len;
            best_d = d;
        }
        d += 1;
    }
    println!("{}", best_d);
    println!("{}", best_len);
}
