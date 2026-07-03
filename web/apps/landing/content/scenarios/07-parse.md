---
label: Parse an integer
file: parse.axle
notes:
  C: >-
    strtol with a manual errno + endptr check — the only way to know it actually failed.
  'C++': >-
    std::stoi throws on bad input; clean enough, once you remember to catch it.
  Rust: >-
    parse() returns a Result; unwrap_or gives a default in one line. Tidy and explicit.
  Go: >-
    strconv.Atoi returns (int, error) — the idiomatic Go two-value shape.
  Java: >-
    Integer.parseInt throws NumberFormatException; wrap it to fall back.
---

```axle
fn toInt(s : string) : i32 {
    try {
        return I32::parse(s);
    } catch e : ParseException {
        return 0;
    }
}
```

```c
#include <stdlib.h>
#include <errno.h>

int to_int(const char *s) {
    errno = 0;
    char *end;
    long v = strtol(s, &end, 10);
    if (errno != 0 || *end != '\0') return 0;
    return (int)v;
}
```

```cpp
int to_int(const std::string& s) {
    try {
        return std::stoi(s);
    } catch (const std::exception&) {
        return 0;
    }
}
```

```rust
fn to_int(s: &str) -> i32 {
    s.parse::<i32>().unwrap_or(0)
}
```

```go
func toInt(s string) int {
    v, err := strconv.Atoi(s)
    if err != nil {
        return 0
    }
    return v
}
```

```java
int toInt(String s) {
    try {
        return Integer.parseInt(s);
    } catch (NumberFormatException e) {
        return 0;
    }
}
```
