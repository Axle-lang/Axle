use std::collections::HashMap;

// Park–Miller minimal-standard LCG (matches the other hashmap benches).
fn lcg(s: i64) -> i64 {
    (s * 48271) % 2147483647
}

// Insert `rounds` entries into `m`, threading and returning the seed so
// the caller keeps the deterministic stream going.
fn stir(m: &mut HashMap<i64, i64>, seed: i64, rounds: i64, keyspace: i64) -> i64 {
    let mut s = seed;
    let mut i = 0;
    while i < rounds {
        s = lcg(s);
        let key = s % keyspace;
        let val = s % 100000;
        m.insert(key, val);
        i += 1;
    }
    s
}

// `count` single-probe lookups; returns the checksum of the hits.
fn probe(m: &HashMap<i64, i64>, seed: i64, count: i64, keyspace: i64) -> i64 {
    let mut s = seed;
    let mut sum = 0;
    let mut i = 0;
    while i < count {
        s = lcg(s);
        let k = s % keyspace;
        sum += *m.get(&k).unwrap_or(&0);
        i += 1;
    }
    sum
}

// Allocate a local map, fill it through a nested loop (outer × inner ≥
// 1000 puts), probe it ≥ 30×, then drop it at scope exit. Returns a
// scalar checksum so the map itself never escapes this frame.
fn brew(seed: i64, outer: i64, inner: i64, keyspace: i64) -> i64 {
    let mut m: HashMap<i64, i64> = HashMap::new();
    let mut s = seed;
    let mut a = 0;
    while a < outer {
        s = stir(&mut m, s, inner, keyspace);
        a += 1;
    }
    let hits = probe(&m, s, 30, keyspace);
    let result = hits + m.len() as i64;
    result
}

// Allocate a map, fill it with ≥ 1000 entries, and hand ownership back to
// the caller — the map ESCAPES this frame.
fn forge(seed: i64, rounds: i64, keyspace: i64) -> HashMap<i64, i64> {
    let mut m: HashMap<i64, i64> = HashMap::new();
    stir(&mut m, seed, rounds, keyspace);
    m
}

// Orchestrate `reps` brews plus periodic escaping forges, threading the
// LCG from `seed0` and accumulating a checksum + the total live-key
// volume.
fn concoct(reps: i64, keyspace: i64, seed0: i64) -> i64 {
    let mut total = 0;
    let mut volume = 0;
    let mut seed: i64 = seed0;
    let mut r = 0;
    while r < reps {
        seed = lcg(seed);
        let outer = 2 + (seed % 3);
        let inner = 600 + (seed % 400);
        total += brew(seed, outer, inner, keyspace);

        // Every third rep, forge an escaping map and probe it.
        if r % 3 == 0 {
            seed = lcg(seed);
            let big: HashMap<i64, i64> = forge(seed, 1200, keyspace);
            total += probe(&big, seed, 30, keyspace);
            volume += big.len() as i64;
        }
        r += 1;
    }
    total + volume
}

fn main() {
    let keyspace: i64 = 50000;
    let reps: i64 = 150;
    let outer_runs: i64 = 36;

    // Thread one LCG across every run so each `concoct` sees a distinct
    // seed — 5,400 brewed maps + 1,800 escaping forges, every one
    // allocating, rehashing, and (for the locals) freeing its three
    // internal buffers. Sized so the workload stays well under the
    // per-run budget while remaining clear of timer noise.
    let mut grand: i64 = 0;
    let mut seed: i64 = 777767;
    let mut run = 0;
    while run < outer_runs {
        seed = lcg(seed);
        grand += concoct(reps, keyspace, seed);
        run += 1;
    }

    println!("{}", grand);
    println!("{}", reps * outer_runs);
}
