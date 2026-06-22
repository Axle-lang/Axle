// Project-Euler #10 generalised — sum of all primes below N via the
// Sieve of Eratosthenes.
// Equivalent to euler10_sum_primes_sieve.{axle,c,cpp} — same N, same sieve
// bounds (i*i < N), same i64 sum, same printed value.
//
// Index variables are i32 (every value stays below 2^31); only the prime
// sum is i64. Same shape across all four languages.
//
// Compile with:
//   rustc -C opt-level=3 -o euler10_rs_o3 euler10_sum_primes_sieve.rs

const N: i32 = 27000000;

fn main() {
    // 0 = prime candidate, 1 = composite.
    let mut sieve: Vec<i32> = vec![0i32; N as usize];
    sieve[0] = 1;
    sieve[1] = 1;

    let mut i: i32 = 2;
    while i * i < N {
        if sieve[i as usize] == 0 {
            let mut j: i32 = i * i;
            while j < N {
                sieve[j as usize] = 1;
                j += i;
            }
        }
        i += 1;
    }

    let mut sum: i64 = 0;
    let mut k: i32 = 2;
    while k < N {
        if sieve[k as usize] == 0 {
            sum += k as i64;
        }
        k += 1;
    }

    println!("{}", sum);
}
