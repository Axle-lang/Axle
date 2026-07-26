// Project-Euler #20 generalised — digit sum of N! for a large N.
// N! is held as a little-endian decimal big-integer (one digit per i32
// slot) and multiplied in place by k = 2, 3, …, N with an explicit carry
// chain — the measured kernel. Prints the digit count of N!, then the
// digit sum.
// Equivalent to euler20_factorial_digit_sum.{axle,cpp} — same N, same
// digit-array capacity, same carry loop, same two printed lines.
//
// Compile with:
//   rustc -C opt-level=3 -o euler20_rs_o3 euler20_factorial_digit_sum.rs

const N: i32 = 10000;
const CAP: usize = 40000;

fn main() {
    let mut digits: Vec<i32> = vec![0i32; CAP];
    digits[0] = 1;
    let mut len: i32 = 1;

    let mut k: i32 = 2;
    while k <= N {
        let mut carry: i32 = 0;
        let mut i: i32 = 0;
        while i < len {
            let v: i32 = digits[i as usize] * k + carry;
            digits[i as usize] = v % 10;
            carry = v / 10;
            i += 1;
        }
        while carry > 0 {
            digits[len as usize] = carry % 10;
            carry /= 10;
            len += 1;
        }
        k += 1;
    }

    let mut sum: i64 = 0;
    let mut j: i32 = 0;
    while j < len {
        sum += digits[j as usize] as i64;
        j += 1;
    }

    println!("{}", len);
    println!("{}", sum);
}
