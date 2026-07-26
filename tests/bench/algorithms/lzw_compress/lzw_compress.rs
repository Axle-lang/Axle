// LZW compression — the dictionary coder behind GIF, TIFF and `compress`,
// and the classic "growing hash map keyed by (prefix, symbol)" workload.
//
// The input is a synthetic 27-symbol stream: four symbols out of five are
// copied from LAG positions back, the fifth is fresh LCG noise — long
// recurring runs broken by novelty, which is what makes the dictionary
// grow instead of staying near-empty (random) or saturating (periodic).
// It is generated in memory, so there is no I/O. The coder is textbook
// LZW: dictionary keyed
// by `prefix_code * 256 + symbol`, codes 0..255 implicit, on a miss emit
// the prefix / add the extension / restart at the current symbol. The
// dictionary is never reset and grows to ~1M entries.
//
// Fair-play notes: same input stream, same key encoding, same emit rule,
// one map lookup per symbol and one insert per emitted code in all three
// languages, each using its own stdlib hash map (Rust's default SipHash
// here).
//
// Equivalent to lzw_compress.{axle,cpp} — same three printed lines
// (emitted codes, dictionary size, rolling checksum of the code stream).
//
// Compile with:
//   rustc -C opt-level=3 -o lzw_compress_rs_o3 lzw_compress.rs

use std::collections::HashMap;

const L: i64 = 4000000;
const ALPHA: i64 = 27;
const LAG: i64 = 4096;
const MODULUS: i64 = 1000000007;

fn main() {
    let mut data: Vec<i32> = vec![0i32; L as usize];
    let mut seed: i64 = 13579;
    let mut i: i64 = 0;
    while i < L {
        seed = (seed * 48271) % 2147483647;
        if i < LAG || seed % 5 == 0 {
            data[i as usize] = (seed % ALPHA) as i32;
        } else {
            data[i as usize] = data[(i - LAG) as usize];
        }
        i += 1;
    }

    let mut dict: HashMap<i64, i64> = HashMap::new();
    let mut next_code: i64 = 256;

    let mut emitted: i64 = 0;
    let mut checksum: i64 = 0;

    let mut cur: i64 = data[0] as i64;
    let mut k: i64 = 1;
    while k < L {
        let sym = data[k as usize] as i64;
        let key = cur * 256 + sym;
        match dict.get(&key) {
            Some(v) => {
                cur = *v;
            }
            None => {
                emitted += 1;
                checksum = (checksum * 31 + cur) % MODULUS;
                dict.insert(key, next_code);
                next_code += 1;
                cur = sym;
            }
        }
        k += 1;
    }

    emitted += 1;
    checksum = (checksum * 31 + cur) % MODULUS;

    println!("{}", emitted);
    println!("{}", next_code);
    println!("{}", checksum);
}
