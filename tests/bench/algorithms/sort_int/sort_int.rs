fn main() {
    let n: i64 = 2000000;
    let mut v: Vec<i64> = Vec::with_capacity(n as usize);
    let mut seed: i64 = 12345;
    for _ in 0..n {
        seed = (seed * 48271) % 2147483647;
        v.push(seed % 1000000);
    }
    v.sort_unstable();
    let mut sum: i64 = 0;
    for i in 0..n as usize {
        sum += v[i];
    }
    println!("{}", sum);
    println!("{}", v[0]);
    println!("{}", v[(n / 2) as usize]);
    println!("{}", v[(n - 1) as usize]);
}
