---
file: pool.axle
title: 'Fan out, join in order.'
note: >-
  spawn hands back a typed Future; await takes its result. No pool to size, no shutdown to call, nothing to cast back.
---

```axle
/** Sum of squares over a half-open range. */
fn squares(lo : i32, hi : i32) : i64 {
    let mut acc : i64 = 0;
    for (x of lo..hi) {
        acc = acc + (x as i64) * (x as i64);
    }
    return acc;
}

fn main() : i32 {
    let mut jobs : Future<i64>[4];
    for (i of 0..4) {
        // Fan out — one job per quarter of the range.
        jobs[i] = spawn squares(i * 250000, (i + 1) * 250000);
    }

    let mut total : i64 = 0;
    for (i of 0..4) {
        // Fan in, in order.
        total = total + await jobs[i];
    }

    println(total);
    return 0;
}
```
