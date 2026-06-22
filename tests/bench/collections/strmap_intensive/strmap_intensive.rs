// String-keyed HashMap stress workload — std::collections::HashMap.
// Mirrors strmap_intensive.axle / strmap_intensive.cpp.

use std::collections::HashMap;

fn main() {
    const INSERTS: usize = 50_000;
    const LOOKUPS: usize = 500_000;
    const KEYSPACE: i64 = 20_000;

    let pool: Vec<String> = (0..KEYSPACE).map(|i| format!("key_{}", i)).collect();

    let mut m: HashMap<String, i32> = HashMap::with_capacity(16);

    let mut seed: i64 = 12345;
    for _ in 0..INSERTS {
        seed = (seed * 48271) % 2_147_483_647;
        let key_idx = (seed % KEYSPACE) as usize;
        let value = (seed % 100_000) as i32;
        m.insert(pool[key_idx].clone(), value);
    }

    let mut sum: i64 = 0;
    let mut hits: i32 = 0;
    for j in 0..LOOKUPS {
        let idx = j % (KEYSPACE as usize);
        if let Some(&v) = m.get(&pool[idx]) {
            hits += 1;
            sum += v as i64;
        }
    }

    println!("{}", m.len() as i32);
    println!("{}", hits);
    println!("{}", sum);
}
