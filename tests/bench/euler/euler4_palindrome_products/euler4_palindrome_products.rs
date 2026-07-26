// Project-Euler #4 generalised — palindromic products of two 4-digit
// numbers.
// Every product of a pair LOW <= a <= b <= HIGH is palindrome-tested (no
// `p > best` pre-filter), so the kernel is the reverse-digits loop over
// all ~40.5M products. All arithmetic is i64.
// Equivalent to euler4_palindrome_products.{axle,cpp} — same bounds, same
// pair order, same test on every product, same three printed lines.
//
// Compile with:
//   rustc -C opt-level=3 -o euler4_rs_o3 euler4_palindrome_products.rs

const LOW: i64 = 1000;
const HIGH: i64 = 9999;

#[inline]
fn reverse_digits(n: i64) -> i64 {
    let mut r: i64 = 0;
    let mut x = n;
    while x > 0 {
        r = r * 10 + x % 10;
        x /= 10;
    }
    r
}

fn main() {
    let mut best: i64 = 0;
    let mut count: i64 = 0;
    let mut total: i64 = 0;

    let mut a: i64 = LOW;
    while a <= HIGH {
        let mut b: i64 = a;
        while b <= HIGH {
            let p = a * b;
            if p == reverse_digits(p) {
                count += 1;
                total += p;
                if p > best {
                    best = p;
                }
            }
            b += 1;
        }
        a += 1;
    }

    println!("{}", best);
    println!("{}", count);
    println!("{}", total);
}
