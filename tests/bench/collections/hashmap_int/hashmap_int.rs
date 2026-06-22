use std::collections::HashMap;

fn main() {
    let inserts: i64 = 2_000_000;
    let lookups: i64 = 2_000_000;
    let keyspace: i64 = 800_000;

    let mut m: HashMap<i64, i64> = HashMap::new();

    let mut seed: i64 = 12345;
    for _ in 0..inserts {
        seed = (seed * 48271) % 2147483647;
        let key = seed % keyspace;
        let val = seed % 100000;
        m.insert(key, val);
    }

    let mut sum: i64 = 0;
    for j in 0..lookups {
        let k = j % keyspace;
        if let Some(v) = m.get(&k) {
            sum += v;
        }
    }

    println!("{}", m.len() as i64);
    println!("{}", sum);
}
