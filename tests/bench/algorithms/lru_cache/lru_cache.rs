// LRU cache simulation — the eviction policy in every page cache, CDN
// edge, ORM identity map and CPU-adjacent software cache.
//
// A HashMap maps key → slot; recency order is an intrusive doubly-linked
// list over three parallel slot arrays (key, prev, next). A hit unlinks its
// slot and relinks it at the head; a miss on a full cache takes the tail
// slot, drops that key from the map, and reuses the slot.
//
// The access trace is a deterministic LCG skewed with `k = u * u / KS`, so
// a small set of hot keys dominates and the cache earns a real hit rate.
//
// Fair-play notes: same capacity, same trace, same list surgery, one map
// lookup per access plus one insert per miss and one remove per eviction in
// every language; each language uses its own stdlib hash map (Rust's
// default SipHash here).
//
// Equivalent to lru_cache.{axle,cpp} — same three printed lines (hits,
// misses, evictions).
//
// Compile with:
//   rustc -C opt-level=3 -o lru_cache_rs_o3 lru_cache.rs

use std::collections::HashMap;

const CAP: i64 = 100000;
const TRACE: i64 = 3000000;
const KS: i64 = 400000;

fn main() {
    let mut slot_key: Vec<i64> = vec![0i64; CAP as usize];
    let mut prev: Vec<i32> = vec![0i32; CAP as usize];
    let mut next: Vec<i32> = vec![0i32; CAP as usize];

    let mut index: HashMap<i64, i64> = HashMap::new();

    let mut head: i64 = -1;
    let mut tail: i64 = -1;
    let mut used: i64 = 0;

    let mut hits: i64 = 0;
    let mut misses: i64 = 0;
    let mut evictions: i64 = 0;

    let mut seed: i64 = 20260726;
    let mut t: i64 = 0;
    while t < TRACE {
        seed = (seed * 48271) % 2147483647;
        let u = seed % KS;
        let k = (u * u) / KS;

        let mut s: i64 = match index.get(&k) {
            Some(v) => *v,
            None => -1,
        };
        let mut relink = false;

        if s >= 0 {
            hits += 1;
            relink = true;
        } else {
            misses += 1;
            if used < CAP {
                s = used;
                used += 1;
            } else {
                s = tail;
                evictions += 1;
                index.remove(&slot_key[s as usize]);
                relink = true;
            }
            slot_key[s as usize] = k;
            index.insert(k, s);
        }

        if relink {
            let p = prev[s as usize] as i64;
            let n = next[s as usize] as i64;
            if p >= 0 {
                next[p as usize] = n as i32;
            } else {
                head = n;
            }
            if n >= 0 {
                prev[n as usize] = p as i32;
            } else {
                tail = p;
            }
        }

        prev[s as usize] = -1;
        next[s as usize] = head as i32;
        if head >= 0 {
            prev[head as usize] = s as i32;
        }
        head = s;
        if tail < 0 {
            tail = s;
        }

        t += 1;
    }

    println!("{}", hits);
    println!("{}", misses);
    println!("{}", evictions);
}
