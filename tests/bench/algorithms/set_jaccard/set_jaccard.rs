// Deduplication + Jaccard similarity of two large id streams — the shape
// of near-duplicate detection, audience overlap, and "which shingles do
// these two documents share".
//
// Two deterministic LCG streams are deduplicated into HashSets (most adds
// are rejected repeats). The intersection is counted by replaying stream B
// and probing set A, with a `counted` set making "each distinct element
// once" precise without iterating a set — Axle cannot walk a set, so all
// three languages probe from the source stream.
//
// Fair-play notes: same streams, same probe order, same probe counts, each
// language using its own stdlib hash set (Rust's default SipHash here).
//
// Equivalent to set_jaccard.{axle,cpp} — same four printed lines (|A|,
// |B|, |A ∩ B|, |A ∪ B|).
//
// Compile with:
//   rustc -C opt-level=3 -o set_jaccard_rs_o3 set_jaccard.rs

use std::collections::HashSet;

const NA: i64 = 3000000;
const NB: i64 = 3000000;
const SPACE_A: i64 = 1500000;
const SPACE_B: i64 = 1500000;
const OFFSET: i64 = 750000;

fn main() {
    let mut a: HashSet<i64> = HashSet::new();
    let mut seed: i64 = 11111;
    let mut i: i64 = 0;
    while i < NA {
        seed = (seed * 48271) % 2147483647;
        a.insert(seed % SPACE_A);
        i += 1;
    }

    let mut b: HashSet<i64> = HashSet::new();
    let mut seed_b: i64 = 22222;
    let mut j: i64 = 0;
    while j < NB {
        seed_b = (seed_b * 48271) % 2147483647;
        b.insert(OFFSET + seed_b % SPACE_B);
        j += 1;
    }

    let mut counted: HashSet<i64> = HashSet::new();
    let mut overlap: i64 = 0;
    seed_b = 22222;
    let mut k: i64 = 0;
    while k < NB {
        seed_b = (seed_b * 48271) % 2147483647;
        let v = OFFSET + seed_b % SPACE_B;
        if a.contains(&v) && !counted.contains(&v) {
            counted.insert(v);
            overlap += 1;
        }
        k += 1;
    }

    let union_size = a.len() as i64 + b.len() as i64 - overlap;

    println!("{}", a.len() as i64);
    println!("{}", b.len() as i64);
    println!("{}", overlap);
    println!("{}", union_size);
}
