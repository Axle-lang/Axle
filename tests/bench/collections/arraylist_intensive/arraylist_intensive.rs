// Intensive ArrayList benchmark — Rust reference variant.
// Shared logic with arraylist_intensive.axle / arraylist_intensive.cpp.
// See the .axle file for the workload description.

fn main() {
    let inserts: i64 = 2_000_000;
    let reads: i64 = 2_000_000;
    let writes: i64 = 500_000;

    let mut v: Vec<i64> = Vec::new();

    let mut seed: i64 = 12345;
    for _ in 0..inserts {
        seed = (seed * 48271) % 2147483647;
        v.push(seed % 100000);
    }
    let size64: i64 = v.len() as i64;
    println!("{}", size64);

    let mut seed_r: i64 = 33333;
    let mut sum1: i64 = 0;
    for _ in 0..reads {
        seed_r = (seed_r * 48271) % 2147483647;
        let idx = (seed_r % size64) as usize;
        sum1 += v[idx];
    }
    println!("{}", sum1);

    let mut seed_w: i64 = 55555;
    for _ in 0..writes {
        seed_w = (seed_w * 48271) % 2147483647;
        let widx = (seed_w % size64) as usize;
        let wval = seed_w % 100000;
        v[widx] = wval;
    }

    let mut seed_r2: i64 = 99999;
    let mut sum2: i64 = 0;
    for _ in 0..reads {
        seed_r2 = (seed_r2 * 48271) % 2147483647;
        let kidx = (seed_r2 % size64) as usize;
        sum2 += v[kidx];
    }
    println!("{}", sum2);
}
