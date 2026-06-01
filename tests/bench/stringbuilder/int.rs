// StringBuilder benchmark #2 — Rust reference (String + i64::to_string).
// Shared logic with int.axle / int.cpp — see the .axle file.

fn main() {
    let n: i64 = 500_000;
    let mut sb = String::new();

    let mut seed: i64 = 12345;
    for _ in 0..n {
        seed = (seed * 48271) % 2147483647;
        sb.push_str(&(seed % 100000).to_string());
        sb.push(',');
    }

    let len = sb.len() as i64;
    let b = sb.as_bytes();
    println!("{}", len);
    println!("{}", b[0]);
    println!("{}", b[(len - 1) as usize]);
}
