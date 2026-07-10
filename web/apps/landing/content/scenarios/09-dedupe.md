---
label: Count uniques
file: dedupe.axle
notes:
  C: >-
    No set type — you build a hash table or sort-and-scan before you can dedupe a thing.
  'C++': >-
    unordered_set from the range, then .size(). Just as clean as Axle here.
  Rust: >-
    collect the iterator into a HashSet and take its len. A tidy one-liner.
  Go: >-
    A map[string]struct{} stands in for a set — idiomatic, if a little bare.
  Java: >-
    new HashSet<>(words).size() — one line, and fair to call elegant.
---

```axle
use std::collections::ArrayList;
use std::collections::HashSet;

fn unique(words : ArrayList<string>) : i32 {
    let seen : HashSet<string> = new HashSet<string>();
    for (i of 0..words.size()) {
        let w : string | null = words.get(i);
        if (w != null) {
            seen.add(w);
        }
    }
    return seen.size();
}
```

```c
// C has no set. You bring a hash table
// (buckets, a hash function, collision
// chains, resize-on-load) or sort the
// array and count the runs — first.
```

```cpp
int unique(const std::vector<std::string>& words) {
    std::unordered_set<std::string> seen(words.begin(), words.end());
    return seen.size();
}
```

```rust
fn unique(words: &[String]) -> usize {
    words.iter().collect::<HashSet<_>>().len()
}
```

```go
func unique(words []string) int {
    seen := make(map[string]struct{})
    for _, w := range words {
        seen[w] = struct{}{}
    }
    return len(seen)
}
```

```java
int unique(List<String> words) {
    return new HashSet<>(words).size();
}
```
