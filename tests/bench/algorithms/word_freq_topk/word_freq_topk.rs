// Word-frequency counting + top-K extraction — the tally at the bottom of
// every log analyser, search indexer and tf-idf pipeline.
//
// Phase 1 materialises a fixed vocabulary of V owned strings. Phase 2
// streams T tokens drawn from it by a deterministic LCG, skewed with
// `idx = u * u / V` for a Zipf-like distribution. Phase 3 extracts the top
// K by repeated max-scan over the first-seen index list.
//
// Fair-play notes — identical actions in all three languages: two map
// probes per token (read the count, write count+1) with the key cloned
// only on first sight, which is why the write is a `get_mut` / `insert`
// pair rather than an unconditional `insert(k.clone(), …)`; each language
// uses its own stdlib hash container and therefore its own hasher (Rust's
// default SipHash here); the top-K scan walks the first-seen list and
// breaks ties with a strict `>`.
//
// Equivalent to word_freq_topk.{axle,cpp} — same V, T, K, same LCG, same
// probe count, same three printed lines.
//
// Compile with:
//   rustc -C opt-level=3 -o word_freq_topk_rs_o3 word_freq_topk.rs

use std::collections::HashMap;

const V: i64 = 200000;
const T: i64 = 3000000;
const K: i64 = 10;

fn main() {
    let words: Vec<String> = (0..V).map(|p| p.to_string()).collect();

    let mut counts: HashMap<String, i64> = HashMap::new();

    let mut seen: Vec<i64> = vec![0i64; V as usize];
    let mut nseen: i64 = 0;

    let mut seed: i64 = 12345;
    let mut t: i64 = 0;
    while t < T {
        seed = (seed * 48271) % 2147483647;
        let u = seed % V;
        let idx = (u * u) / V;
        let w: &String = &words[idx as usize];

        // Probe 1 — read the current count.
        let c: i64 = match counts.get(w) {
            Some(v) => *v,
            None => 0,
        };
        if c == 0 {
            seen[nseen as usize] = idx;
            nseen += 1;
        }
        // Probe 2 — write count+1; clones the key only when absent.
        match counts.get_mut(w) {
            Some(v) => *v = c + 1,
            None => {
                counts.insert(w.clone(), c + 1);
            }
        }
        t += 1;
    }

    let mut taken: Vec<bool> = vec![false; V as usize];
    let mut top1: i64 = 0;
    let mut top_sum: i64 = 0;
    let mut k: i64 = 0;
    while k < K {
        let mut best_count: i64 = -1;
        let mut best_idx: i64 = 0;
        let mut i: i64 = 0;
        while i < nseen {
            let vi = seen[i as usize];
            if !taken[vi as usize] {
                let c: i64 = match counts.get(&words[vi as usize]) {
                    Some(v) => *v,
                    None => 0,
                };
                if c > best_count {
                    best_count = c;
                    best_idx = vi;
                }
            }
            i += 1;
        }
        taken[best_idx as usize] = true;
        if k == 0 {
            top1 = best_count;
        }
        top_sum += best_count;
        k += 1;
    }

    println!("{}", counts.len() as i64);
    println!("{}", top1);
    println!("{}", top_sum);
}
