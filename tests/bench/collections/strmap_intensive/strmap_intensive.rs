// String-hasher throughput benchmark — Rust reference.
//
// A hand-rolled open-addressing hash map mirroring the Axle `StrMap` and
// the C++ sibling: linear probing, cached hashes, a 0.75 load factor and
// ×2 growth. Each language uses its own native string hasher — here
// `DefaultHasher` (SipHash), the one `std::collections::HashMap` itself
// uses. The three siblings measure the hasher + probe loop over an
// identical layout, not one language's stdlib container against another's.
//
// The three printed lines (size, hits, checksum) are byte-identical to
// the Axle and C++ siblings — they depend only on which keys/values were
// stored, never on a hasher's probe order.
//
// Compile with:
//   rustc -C opt-level=3 -C target-cpu=native -o strmap_intensive_rs strmap_intensive.rs

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

fn hash_key(key: &str) -> u64 {
    let mut h = DefaultHasher::new();
    key.hash(&mut h);
    h.finish()
}

struct StrMap {
    keys: Vec<String>,
    values: Vec<i32>,
    hashes: Vec<u64>,
    states: Vec<u8>, // 0 = empty, 1 = occupied
    cap: usize,
    len: usize,
    mask: usize,
}

impl StrMap {
    fn new(initial_cap: usize) -> Self {
        let mut p = 1usize;
        while p < initial_cap.max(4) {
            p *= 2;
        }
        StrMap {
            keys: vec![String::new(); p],
            values: vec![0; p],
            hashes: vec![0; p],
            states: vec![0; p],
            cap: p,
            len: 0,
            mask: p - 1,
        }
    }

    fn insert_cached(&mut self, key: String, value: i32, h: u64) {
        let mut i = (h as usize) & self.mask;
        loop {
            if self.states[i] == 0 {
                self.keys[i] = key;
                self.values[i] = value;
                self.hashes[i] = h;
                self.states[i] = 1;
                self.len += 1;
                return;
            }
            i = (i + 1) & self.mask;
        }
    }

    fn rehash(&mut self, new_cap: usize) {
        let old_keys = std::mem::replace(&mut self.keys, vec![String::new(); new_cap]);
        let old_values = std::mem::replace(&mut self.values, vec![0; new_cap]);
        let old_hashes = std::mem::replace(&mut self.hashes, vec![0; new_cap]);
        let old_states = std::mem::replace(&mut self.states, vec![0; new_cap]);
        let old_cap = self.cap;
        self.cap = new_cap;
        self.mask = new_cap - 1;
        self.len = 0;
        for r in 0..old_cap {
            if old_states[r] == 1 {
                self.insert_cached(old_keys[r].clone(), old_values[r], old_hashes[r]);
            }
        }
    }

    fn put(&mut self, key: &str, value: i32) {
        if self.len * 4 >= self.cap * 3 {
            self.rehash(self.cap * 2);
        }
        let h = hash_key(key);
        let mut i = (h as usize) & self.mask;
        loop {
            if self.states[i] == 0 {
                self.keys[i] = key.to_string();
                self.values[i] = value;
                self.hashes[i] = h;
                self.states[i] = 1;
                self.len += 1;
                return;
            }
            if self.hashes[i] == h && self.keys[i] == key {
                self.values[i] = value;
                return;
            }
            i = (i + 1) & self.mask;
        }
    }

    fn get(&self, key: &str) -> Option<i32> {
        let h = hash_key(key);
        let mut i = (h as usize) & self.mask;
        let mut probed = 0;
        while probed < self.cap {
            if self.states[i] == 0 {
                return None;
            }
            if self.hashes[i] == h && self.keys[i] == key {
                return Some(self.values[i]);
            }
            i = (i + 1) & self.mask;
            probed += 1;
        }
        None
    }
}

fn main() {
    const INSERTS: usize = 50_000;
    const LOOKUPS: usize = 500_000;
    const KEYSPACE: i64 = 20_000;

    let pool: Vec<String> = (0..KEYSPACE).map(|i| format!("key_{}", i)).collect();
    let mut m = StrMap::new(16);

    let mut seed: i64 = 12345;
    for _ in 0..INSERTS {
        seed = (seed * 48271) % 2_147_483_647;
        let key_idx = (seed % KEYSPACE) as usize;
        let value = (seed % 100_000) as i32;
        m.put(&pool[key_idx], value);
    }

    let mut sum: i64 = 0;
    let mut hits: i32 = 0;
    for j in 0..LOOKUPS {
        let idx = j % (KEYSPACE as usize);
        if let Some(v) = m.get(&pool[idx]) {
            hits += 1;
            sum += v as i64;
        }
    }

    println!("{}", m.len as i32);
    println!("{}", hits);
    println!("{}", sum);
}
