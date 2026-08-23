---
file: pool.axle
title: 'Use every core you paid for.'
note: >-
  spawn hands back a Task; join() waits for its result. One OS thread per job, and the results come back typed.
---

```axle
/** Sum of squares over a half-open range — one job's worth of work. */
fn squares(lo : i32, hi : i32) : i64 {
    let acc : i64 = 0;
    for (x of lo..hi) {
        acc = acc + (x as i64) * (x as i64);
    }
    return acc;
}

fn main() : i32 {
    let jobs : Task<i64>[4];
    for (i of 0..4) {
        jobs[i] = spawn squares(i * 250000, (i + 1) * 250000);   // fan out
    }

    let total : i64 = 0;
    for (i of 0..4) {
        total = total + jobs[i].join();                          // fan in
    }

    Console::println(total);
    return 0;
}
```
