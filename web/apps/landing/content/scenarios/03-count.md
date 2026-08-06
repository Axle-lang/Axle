---
label: Count words
file: count.axle
notes:
  C: >-
    The standard library has no map type at all — the data structure is your first task.
  'C++': >-
    operator[] default-constructs the value for you. Axle’s getOrDefault is explicit about it.
  Rust: >-
    The entry API works — once you learn entry/or_insert and clone the key.
  Go: >-
    Go’s built-in map is just as clean. Axle adds generic types you actually name.
  Java: >-
    merge plus a method reference does it — once you know merge exists.
---

```axle
use std::collections::arraylist::ArrayList;
use std::collections::hashmap::HashMap;

fn count(words : ArrayList<string>) : HashMap<string, i32> {
    let counts = new HashMap<string, i32>();
    for (i of 0..words.size()) {
        let w = words.get(i);
        if (w != null) {
            counts.put(w, counts.getOrDefault(w, 0) + 1);
        }
    }
    return counts;
}
```

```c
// C has no standard hash map.
// Before you can count a word you
// bring or build one: buckets,
// a hash function, collision chains,
// resize-on-load, and the frees.
```

```cpp
std::map<std::string,int> count(
        const std::vector<std::string>& words) {
    std::map<std::string,int> counts;
    for (auto& w : words) counts[w]++;
    return counts;
}
```

```rust
fn count(words: &[String]) -> HashMap<String, i32> {
    let mut counts = HashMap::new();
    for w in words {
        *counts.entry(w.clone()).or_insert(0) += 1;
    }
    counts
}
```

```go
func count(words []string) map[string]int {
    counts := map[string]int{}
    for _, w := range words {
        counts[w]++
    }
    return counts
}
```

```java
Map<String,Integer> count(List<String> words) {
    var counts = new HashMap<String,Integer>();
    for (String w : words) {
        counts.merge(w, 1, Integer::sum);
    }
    return counts;
}
```
