// StringBuilder benchmark #1 — Rust reference (String::push_str).
// Shared logic with append.axle / append.cpp — see the .axle file.

fn main() {
    let n: i64 = 1_000_000;
    let chunk = "abcdefghijklmnop"; // 16 ASCII bytes

    let mut sb = String::new();
    for _ in 0..n {
        sb.push_str(chunk);
    }

    println!("{}", sb.len() as i64);
}
