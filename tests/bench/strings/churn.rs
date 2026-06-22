// StringBuilder benchmark #3 — Rust reference (push_str + materialise + clear).
// Shared logic with churn.axle / churn.cpp — see the .axle file.

use std::hint::black_box;

fn main() {
    let outer: i64 = 200_000;
    let inner: i64 = 20;
    let chunk = "xyz";

    let mut sb = String::new();
    let mut acc: i64 = 0;
    for _ in 0..outer {
        for _ in 0..inner {
            sb.push_str(chunk);
        }
        let s = black_box(sb.clone()); // materialise (alloc + copy)
        acc += s.as_bytes()[0] as i64;
        sb.clear();
    }

    println!("{}", acc);
}
