// Project-Euler #23 generalised — integers not expressible as the sum of
// two abundant numbers, up to a raised limit.
// Divisor-sum sieve, then a dense list of abundants, then every pair
// a <= b with a + b <= limit stamping `reachable`, then a linear sweep of
// the unstamped indices. Phase 3 (~3e8 pair iterations) dominates.
// The printed total is the P23 answer for every limit at or above 28123.
// Equivalent to euler23_non_abundant_sums.{axle,cpp} — same limit, same
// three phases, same pair order, same printed line.
//
// Compile with:
//   rustc -C opt-level=3 -o euler23_rs_o3 euler23_non_abundant_sums.rs

const LIMIT: i32 = 100000;
const ABUNDANT_CAP: usize = 26000;

fn main() {
    let mut divisor_sum: Vec<i32> = vec![0i32; (LIMIT + 1) as usize];
    let mut i: i32 = 1;
    while i <= LIMIT / 2 {
        let mut j: i32 = 2 * i;
        while j <= LIMIT {
            divisor_sum[j as usize] += i;
            j += i;
        }
        i += 1;
    }

    let mut abundant: Vec<i32> = vec![0i32; ABUNDANT_CAP];
    let mut na: i32 = 0;
    let mut k: i32 = 12;
    while k <= LIMIT {
        if divisor_sum[k as usize] > k {
            abundant[na as usize] = k;
            na += 1;
        }
        k += 1;
    }

    let mut reachable: Vec<bool> = vec![false; (LIMIT + 1) as usize];
    let mut a: i32 = 0;
    while a < na {
        let mut b: i32 = a;
        while b < na {
            let sum = abundant[a as usize] + abundant[b as usize];
            if sum > LIMIT {
                break;
            }
            reachable[sum as usize] = true;
            b += 1;
        }
        a += 1;
    }

    let mut total: i64 = 0;
    let mut m: i32 = 1;
    while m <= LIMIT {
        if !reachable[m as usize] {
            total += m as i64;
        }
        m += 1;
    }

    println!("{}", total);
}
