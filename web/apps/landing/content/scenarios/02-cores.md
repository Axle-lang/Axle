---
label: Use every core
file: pool.axle
notes:
  C: >-
    No task abstraction in the C library — you orchestrate threads, argument structs and joins yourself.
  'C++': >-
    Close — std::async returns futures too. Axle’s spawn needs no <future> ceremony.
  Rust: >-
    Gorgeous — with the rayon crate. The stdlib alone leaves you managing threads.
  Go: >-
    Goroutines and a channel. Axle hands you a Task you join directly, in order.
  Java: >-
    Executor, pool sizing, futures, manual shutdown. Axle’s threads clean themselves up.
---

```axle
// count_primes(lo, hi) does the real work; this splits it eight ways.
fn total() : i32 {
    let jobs : Task<i32>[8];
    for (i of 0..8) {
        jobs[i] = spawn count_primes(i * 125000, (i + 1) * 125000);
    }
    let sum = 0;
    for (i of 0..8) {
        sum = sum + jobs[i].join();
    }
    return sum;
}
```

```c
// pthreads, by hand:
// 1. an argument struct per job (lo, hi, and a slot for the result)
// 2. a void *(*)(void *) trampoline that unpacks it
// 3. N pthread_create into an array
// 4. N pthread_join
// 5. reduce the results yourself
// (~40 lines before you count a thing)
```

```cpp
int total() {
    std::vector<std::future<int>> jobs;
    for (int i = 0; i < 8; ++i)
        jobs.push_back(std::async(count_primes, i * 125000, (i + 1) * 125000));
    int sum = 0;
    for (auto& f : jobs) sum += f.get();
    return sum;
}
```

```rust
fn total() -> i32 {
    (0..8).into_par_iter()                              // rayon crate
          .map(|i| count_primes(i * 125_000, (i + 1) * 125_000))
          .sum()
}
```

```go
func total() int {
    ch := make(chan int)
    for i := 0; i < 8; i++ {
        go func(k int) { ch <- countPrimes(k*125000, (k+1)*125000) }(i)
    }
    sum := 0
    for i := 0; i < 8; i++ {
        sum += <-ch
    }
    return sum
}
```

```java
int total() throws Exception {
    var pool = Executors.newFixedThreadPool(8);
    var jobs = new ArrayList<Future<Integer>>();
    for (int i = 0; i < 8; i++) {
        int k = i;
        jobs.add(pool.submit(() -> countPrimes(k * 125000, (k + 1) * 125000)));
    }
    int sum = 0;
    for (var f : jobs) sum += f.get();
    pool.shutdown();
    return sum;
}
```
