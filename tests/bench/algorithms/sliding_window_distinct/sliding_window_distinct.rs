// Longest window containing at most K distinct symbols — the two-pointer
// + multiset-count pattern behind rate limiters, session windows, and the
// "longest substring with at most K distinct characters" family.
//
// A HashMap holds the live count of every symbol inside the window. The
// right edge always advances; when the distinct count exceeds K the left
// edge advances, decrementing counts and erasing the entry that reaches
// zero — so the loop exercises the insert, update AND delete paths, which
// insert-only benchmarks never do.
//
// The stream is a deterministic LCG over a 4096-symbol alphabet.
//
// Fair-play notes: same stream, same K, same pointer discipline, same
// per-step probe counts, each language on its own stdlib hash map (Rust's
// default SipHash here).
//
// Equivalent to sliding_window_distinct.{axle,cpp} — same three printed
// lines (best window length, its start, erased-entry count).
//
// Compile with:
//   rustc -C opt-level=3 -o sliding_window_rs_o3 sliding_window_distinct.rs

use std::collections::HashMap;

const T: i64 = 5000000;
const ALPHA: i64 = 4096;
const K: i64 = 1000;

fn main() {
    let mut data: Vec<i32> = vec![0i32; T as usize];
    let mut seed: i64 = 31415927;
    let mut i: i64 = 0;
    while i < T {
        seed = (seed * 48271) % 2147483647;
        data[i as usize] = (seed % ALPHA) as i32;
        i += 1;
    }

    let mut counts: HashMap<i64, i64> = HashMap::new();
    let mut distinct: i64 = 0;
    let mut removals: i64 = 0;

    let mut best_len: i64 = 0;
    let mut best_start: i64 = 0;
    let mut left: i64 = 0;

    let mut right: i64 = 0;
    while right < T {
        let s = data[right as usize] as i64;
        let c: i64 = match counts.get(&s) {
            Some(v) => *v,
            None => 0,
        };
        if c == 0 {
            distinct += 1;
        }
        counts.insert(s, c + 1);

        while distinct > K {
            let ls = data[left as usize] as i64;
            let lc: i64 = match counts.get(&ls) {
                Some(v) => *v,
                None => 0,
            };
            if lc == 1 {
                counts.remove(&ls);
                distinct -= 1;
                removals += 1;
            } else {
                counts.insert(ls, lc - 1);
            }
            left += 1;
        }

        let len = right - left + 1;
        if len > best_len {
            best_len = len;
            best_start = left;
        }
        right += 1;
    }

    println!("{}", best_len);
    println!("{}", best_start);
    println!("{}", removals);
}
