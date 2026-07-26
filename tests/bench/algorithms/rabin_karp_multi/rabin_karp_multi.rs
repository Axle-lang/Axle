// Multi-pattern Rabin–Karp search — one rolling hash over the text against
// a HashSet of pattern fingerprints. This is how rsync finds matching
// blocks, how plagiarism and near-duplicate detectors shingle documents,
// and how a scanner screens thousands of signatures in a single pass.
//
// A polynomial hash `h = (h * BASE + symbol) mod P` over a W-symbol window
// is rolled across the text: the outgoing symbol is subtracted (scaled by
// BASE^(W-1)) and the incoming one folded in, then the fingerprint is
// probed against the set — one modular update plus one probe per position.
// The patterns are windows sampled out of the text itself, so every one is
// guaranteed to be found.
//
// Fair-play notes: same text, same patterns, same hash constants, same
// probe per position, each language on its own stdlib hash set (Rust's
// default SipHash here).
//
// Equivalent to rabin_karp_multi.{axle,cpp} — same two printed lines
// (distinct fingerprints, matching positions).
//
// Compile with:
//   rustc -C opt-level=3 -o rabin_karp_rs_o3 rabin_karp_multi.rs

use std::collections::HashSet;

const L: i64 = 8000000;
const W: i64 = 16;
const PATTERNS: i64 = 20000;
const BASE: i64 = 257;
const P: i64 = 1000000007;

fn main() {
    let mut text: Vec<i32> = vec![0i32; L as usize];
    let mut seed: i64 = 8675309;
    let mut i: i64 = 0;
    while i < L {
        seed = (seed * 48271) % 2147483647;
        text[i as usize] = (seed % 256) as i32;
        i += 1;
    }

    let mut power: i64 = 1;
    let mut e: i64 = 0;
    while e < W - 1 {
        power = (power * BASE) % P;
        e += 1;
    }

    let mut patterns: HashSet<i64> = HashSet::new();
    let mut pseed: i64 = 1234567;
    let mut p: i64 = 0;
    while p < PATTERNS {
        pseed = (pseed * 48271) % 2147483647;
        let start = pseed % (L - W);
        let mut h: i64 = 0;
        let mut k: i64 = 0;
        while k < W {
            h = (h * BASE + text[(start + k) as usize] as i64) % P;
            k += 1;
        }
        patterns.insert(h);
        p += 1;
    }

    let mut hash: i64 = 0;
    let mut j: i64 = 0;
    while j < W {
        hash = (hash * BASE + text[j as usize] as i64) % P;
        j += 1;
    }

    let mut hits: i64 = 0;
    if patterns.contains(&hash) {
        hits += 1;
    }

    let mut pos: i64 = W;
    while pos < L {
        let out = text[(pos - W) as usize] as i64;
        hash = (hash - out * power % P + P) % P;
        hash = (hash * BASE + text[pos as usize] as i64) % P;
        if patterns.contains(&hash) {
            hits += 1;
        }
        pos += 1;
    }

    println!("{}", patterns.len() as i64);
    println!("{}", hits);
}
