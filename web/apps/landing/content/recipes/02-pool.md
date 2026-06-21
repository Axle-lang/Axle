---
file: pool.axle
title: 'Use every core you paid for.'
note: >-
  spawn hands back a Task; join() blocks for its result. One OS thread per job.
---

```axle
fn main() : i32 {
    let jobs : Task<i32>[16];
    for (i of 0..16) {
        jobs[i] = spawn square(i);   // fan out to OS threads
    }
    let total : i32 = 0;
    for (i of 0..16) {
        total = total + jobs[i].join();   // fan in
    }
    return total;
}
```
