---
file: pool.axle
title: 'Use every core you paid for.'
note: >-
  spawn hands back a Task; join() blocks for its result. One OS thread per job.
---

```axle
fn count_primes(lo : i32, hi : i32) : i32 {
    let n = 0;
    for (x of lo..hi) {
        if (x < 2) { continue; }
        let prime = true;
        let d = 2;
        while (d * d <= x) {
            if (x % d == 0) { prime = false; break; }
            d = d + 1;
        }
        if (prime) { n = n + 1; }
    }
    return n;
}

fn main() : i32 {
    let jobs : Task<i32>[8];
    for (i of 0..8) {
        jobs[i] = spawn count_primes(i * 125000, (i + 1) * 125000);   // fan out
    }
    let total = 0;
    for (i of 0..8) {
        total = total + jobs[i].join();                               // fan in
    }
    return total;   // 78498 primes below 1,000,000
}
```
