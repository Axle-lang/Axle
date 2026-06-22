// Intensive HashSet benchmark — Rust reference variant.
// Shared logic with hashset_intensive.axle / hashset_intensive.cpp.
// See the .axle file for the workload description.

use std::collections::HashSet;

fn main() {
    let inserts: i64 = 2_000_000;
    let probes: i64 = 2_000_000;
    let cycles: i64 = 500_000;
    let keyspace: i64 = 800_000;
    let probespace: i64 = 1_600_000;

    let mut s: HashSet<i64> = HashSet::new();

    let mut seed: i64 = 12345;
    for _ in 0..inserts {
        seed = (seed * 48271) % 2147483647;
        s.insert(seed % keyspace);
    }
    println!("{}", s.len() as i64);

    let mut checksum: i64 = 0;
    for j in 0..probes {
        let probe = (j * 31) % probespace;
        if s.contains(&probe) {
            checksum += probe;
        } else {
            checksum += 1;
        }
    }
    println!("{}", checksum);

    let mut seed_rm: i64 = 99999;
    for _ in 0..cycles {
        seed_rm = (seed_rm * 48271) % 2147483647;
        s.remove(&(seed_rm % keyspace));
    }

    let mut seed_add: i64 = 77777;
    for _ in 0..cycles {
        seed_add = (seed_add * 48271) % 2147483647;
        s.insert(seed_add % keyspace);
    }
    println!("{}", s.len() as i64);
}
