---
label: Use every core
file: pool.axle
notes:
  C: >-
    No task abstraction in the C library — you orchestrate threads, arguments and joins yourself.
  'C++': >-
    Close — std::async returns futures too. Axle’s spawn needs no <future> ceremony.
  Rust: >-
    Gorgeous — with the rayon crate. The stdlib alone leaves you managing threads.
  Go: >-
    Goroutines and a channel. Axle hands you a Task you join directly.
  Java: >-
    Executor, pool sizing, futures, manual shutdown. Axle’s threads clean themselves up.
---

```axle
fn total() : i32 {
    let jobs : Task<i32>[16];
    for (i of 0..16) {
        jobs[i] = spawn square(i);
    }
    let sum : i32 = 0;
    for (i of 0..16) {
        sum = sum + jobs[i].join();
    }
    return sum;
}
```

```c
// pthreads, by hand:
// 1. an argument struct per job
// 2. a void *(*)(void *) thread function
// 3. N pthread_create into an array
// 4. N pthread_join
// 5. reduce the results yourself
// (~40 lines before you sum a thing)
```

```cpp
int total() {
    std::vector<std::future<int>> jobs;
    for (int i = 0; i < 16; ++i)
        jobs.push_back(std::async(square, i));
    int sum = 0;
    for (auto& f : jobs) sum += f.get();
    return sum;
}
```

```rust
fn total() -> i32 {
    (0..16).into_par_iter()
           .map(square)
           .sum()              // rayon crate
}
```

```go
func total() int {
    ch := make(chan int)
    for i := 0; i < 16; i++ {
        go func(x int) { ch <- x * x }(i)
    }
    sum := 0
    for i := 0; i < 16; i++ {
        sum += <-ch
    }
    return sum
}
```

```java
int total() throws Exception {
    var pool = Executors.newFixedThreadPool(8);
    var jobs = new ArrayList<Future<Integer>>();
    for (int i = 0; i < 16; i++) {
        int x = i;
        jobs.add(pool.submit(() -> x * x));
    }
    int sum = 0;
    for (var f : jobs) sum += f.get();
    pool.shutdown();
    return sum;
}
```
