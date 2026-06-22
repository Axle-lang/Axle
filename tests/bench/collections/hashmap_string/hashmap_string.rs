use std::collections::HashMap;

fn main() {
    let inserts: i64 = 500_000;
    let lookups: i64 = 500_000;
    let keyspace: i64 = 200_000;

    // Pre-allocate the key pool to match the Axle bench shape.
    let keys: Vec<String> = (0..keyspace).map(|p| p.to_string()).collect();

    let mut m: HashMap<String, i64> = HashMap::new();

    let mut seed: i64 = 12345;
    for _ in 0..inserts {
        seed = (seed * 48271) % 2147483647;
        let key = keys[(seed % keyspace) as usize].clone();
        let val = seed % 100000;
        m.insert(key, val);
    }

    let mut sum: i64 = 0;
    for j in 0..lookups {
        let k = &keys[(j % keyspace) as usize];
        if let Some(v) = m.get(k) {
            sum += v;
        }
    }

    println!("{}", m.len() as i64);
    println!("{}", sum);
}
