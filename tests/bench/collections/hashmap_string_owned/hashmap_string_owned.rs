// `HashMap<String, i64>`: `insert` requires an owned `String`, so each
// iteration clones the pool entry — 500 000 heap allocations plus the byte
// copy. The Axle side pays exactly one copy per stored key too, but *inside*
// `put`: its containers acquire their own reference to every element they
// store, so the caller hands the pool entry over borrowed. Same allocation
// count, same bytes moved, a different side of the call boundary — see the
// Axle header.
//
// `keyspace == inserts`, so all 500 000 puts take the insert branch and every
// one of them allocates. The overwrite-heavy draw (only the first 200 000
// allocate) is the sibling measurement in `hashmap_string`.
use std::collections::HashMap;

fn main() {
    let inserts: i64 = 500_000;
    let lookups: i64 = 500_000;
    let keyspace: i64 = 500_000;

    // Pre-allocate the key pool to match the Axle bench shape.
    let keys: Vec<String> = (0..keyspace).map(|p| p.to_string()).collect();

    let mut m: HashMap<String, i64> = HashMap::new();

    for i in 0..inserts {
        let key = keys[i as usize].clone();
        m.insert(key, i % 100000);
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
