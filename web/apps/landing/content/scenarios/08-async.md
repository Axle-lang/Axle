---
label: Fetch two at once
file: both.axle
notes:
  C: >-
    No async runtime and no HTTP — you bring threads or an event loop, plus a client, by hand.
  'C++': >-
    std::async gives you the concurrency; the HTTP client is still a third-party header.
  Rust: >-
    Excellent with tokio — join! drives both futures. It just needs the runtime and a crate.
  Go: >-
    Two goroutines and a WaitGroup. Concise and idiomatic — Go’s home ground.
  Java: >-
    CompletableFuture composes cleanly, if verbosely — supplyAsync then join.
---

```axle
use std::net::HttpClient;

// Every call is an ordinary function; there is no runtime to start and
// nothing to poll. `spawn` files a request as a task on the carrier pool
// and gives back a Future<string>; starting the second one does not wait for
// the first, so the two exchanges overlap while `both` waits on the first.
fn fetch(url : string) : string ! IOException {
    return new HttpClient().get(url).body();
}

fn both(a : string, b : string) : i32 ! IOException {
    let fa : Future<string> = spawn fetch(a);
    let fb : Future<string> = spawn fetch(b);
    return (await fa).length + (await fb).length;
}
```

```c
// C has no async runtime and no HTTP.
// Two concurrent requests means threads
// (pthreads) or an event loop (libuv),
// plus a client library — all by hand.
```

```cpp
int both(const std::string& a, const std::string& b) {
    auto fa = std::async(std::launch::async, fetch, a);   // fetch() is yours
    auto fb = std::async(std::launch::async, fetch, b);
    return fa.get().size() + fb.get().size();
}
```

```rust
async fn both(a: &str, b: &str) -> reqwest::Result<usize> {
    let (ra, rb) = tokio::join!(fetch(a), fetch(b));   // reqwest crate
    Ok(ra?.len() + rb?.len())
}
```

```go
func both(a, b string) int {
    var ra, rb string
    var wg sync.WaitGroup
    wg.Add(2)
    go func() { defer wg.Done(); ra, _ = get(a) }()
    go func() { defer wg.Done(); rb, _ = get(b) }()
    wg.Wait()
    return len(ra) + len(rb)
}
```

```java
int both(String a, String b) throws Exception {
    var fa = CompletableFuture.supplyAsync(() -> fetch(a));
    var fb = CompletableFuture.supplyAsync(() -> fetch(b));
    return fa.get().length() + fb.get().length();
}
```
