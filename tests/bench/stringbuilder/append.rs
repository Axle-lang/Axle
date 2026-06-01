// StringBuilder benchmark #1 — Rust reference (String::push_str).
// Shared logic with append.axle / append.cpp — see the .axle file.

fn main() {
    let n: i64 = 1_000_000;
    let chunk = "abcdefghijklmnop"; // 16 ASCII bytes

    let mut sb = String::new();
    for _ in 0..n {
        sb.push_str(chunk);
    }

    let len = sb.len() as i64;
    let b = sb.as_bytes();
    println!("{}", len);
    println!("{}", b[0]);
    println!("{}", b[(len / 2) as usize]);
    println!("{}", b[(len - 1) as usize]);
}
