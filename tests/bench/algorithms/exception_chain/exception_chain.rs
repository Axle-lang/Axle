// Equivalent to exception_chain.axle: a failure raised three calls below the
// handler, one iteration in sixteen, carried as a `Result`.
struct Odd;

#[inline(never)]
fn leaf(n: i64) -> Result<i64, Odd> {
    if n % 16 == 0 {
        return Err(Odd);
    }
    Ok(n * 3 + 1)
}

#[inline(never)]
fn middle(n: i64) -> Result<i64, Odd> {
    Ok(leaf(n)? + 2)
}

#[inline(never)]
fn top(n: i64) -> Result<i64, Odd> {
    Ok(middle(n)? ^ 5)
}

#[inline(never)]
fn attempt(n: i64) -> i64 {
    top(n).unwrap_or(-1)
}

fn main() {
    let mut sum: i64 = 0;
    for i in 1..=10_000_000 {
        sum += attempt(i);
    }
    println!("{sum}");
}
