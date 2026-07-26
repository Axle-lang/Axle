// Project-Euler #31 generalised — coin-change ways to a very large
// target, counted modulo 1e9+7.
// Unbounded-knapsack DP: eight passes over a 40 MB i64 array doing
// ways[amount] += ways[amount - coin] at unit stride — sequential memory
// bandwidth plus one constant-divisor modulo per step. The true count
// overflows any fixed-width integer, so the printed value is the DP
// fingerprint mod 1e9+7, identical in all three languages.
// Equivalent to euler31_coin_ways_dp.{axle,cpp} — same target, same coin
// order, same modulus, same printed line.
//
// Compile with:
//   rustc -C opt-level=3 -o euler31_rs_o3 euler31_coin_ways_dp.rs

const TARGET: i32 = 5000000;
const MODULUS: i64 = 1000000007;

fn main() {
    let coins: [i32; 8] = [1, 2, 5, 10, 20, 50, 100, 200];
    let mut ways: Vec<i64> = vec![0i64; (TARGET + 1) as usize];
    ways[0] = 1;

    let mut c: usize = 0;
    while c < 8 {
        let coin = coins[c];
        let mut amount: i32 = coin;
        while amount <= TARGET {
            ways[amount as usize] =
                (ways[amount as usize] + ways[(amount - coin) as usize]) % MODULUS;
            amount += 1;
        }
        c += 1;
    }

    println!("{}", ways[TARGET as usize]);
}
