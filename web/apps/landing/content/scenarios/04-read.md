---
label: Read a file
file: read.axle
notes:
  C: >-
    Open, seek to the end for the size, rewind, malloc, read, close — a manual buffer for one slurp.
  'C++': >-
    An ifstream piped through a stringstream, then .str(). Three objects to read a file.
  Rust: >-
    fs::read_to_string is a clean one-liner — the same shape as Axle.
  Go: >-
    os.ReadFile hands back bytes; you convert to a string yourself.
  Java: >-
    Files.readString finally made this one line — after decades of readers and buffers.
---

```axle
use std::path::Path;
use std::lang::IOException;

fn read(path : string) : string ! IOException {
    return Path::from(path).readText();
}
```

```c
char *read_file(const char *path) {
    FILE *f = fopen(path, "rb");
    if (!f) return NULL;
    fseek(f, 0, SEEK_END);
    long n = ftell(f);
    rewind(f);
    char *buf = malloc(n + 1);
    fread(buf, 1, n, f);
    buf[n] = '\0';
    fclose(f);
    return buf;
}
```

```cpp
std::string read_file(const std::string& path) {
    std::ifstream in(path, std::ios::binary);
    std::stringstream ss;
    ss << in.rdbuf();
    return ss.str();
}
```

```rust
fn read_file(path: &str) -> std::io::Result<String> {
    std::fs::read_to_string(path)
}
```

```go
func readFile(path string) (string, error) {
    b, err := os.ReadFile(path)
    return string(b), err
}
```

```java
String readFile(String path) throws IOException {
    return Files.readString(Path.of(path));
}
```
