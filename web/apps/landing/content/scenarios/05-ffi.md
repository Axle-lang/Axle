---
label: Call C
file: ffi.axle
notes:
  C: >-
    It is just a call — this is C’s home turf, nothing to prove here.
  'C++': >-
    The same call, wrapped in an extern "C" so the linker finds the symbol.
  Rust: >-
    An unsafe extern block, plus the libc crate for the signatures.
  Go: >-
    cgo — a C preamble comment and a toolchain switch, to reach one symbol.
  Java: >-
    The Foreign Function API: a linker, a downcall handle and a method type per function.
---

```axle
@link(symbol = "getpid")
extern "C" fn getpid() : i32;

fn main() : i32 {
    Console::println(getpid());
    return 0;
}
```

```c
#include <unistd.h>
#include <stdio.h>

int main(void) {
    printf("%d\n", getpid());
    return 0;
}
```

```cpp
extern "C" pid_t getpid(void);

int main() {
    std::cout << getpid() << "\n";
}
```

```rust
extern "C" {
    fn getpid() -> i32;
}

fn main() {
    println!("{}", unsafe { getpid() });
}
```

```go
/*
#include <unistd.h>
*/
import "C"
import "fmt"

func main() {
    fmt.Println(C.getpid())
}
```

```java
Linker linker = Linker.nativeLinker();
MethodHandle getpid = linker.downcallHandle(
    linker.defaultLookup().find("getpid").get(),
    FunctionDescriptor.of(ValueLayout.JAVA_INT));
int pid = (int) getpid.invoke();
```
