---
file: libc.axle
title: 'Call C like it lives next door.'
note: >-
  Name the symbol, give it a signature, call it. No glue layer, no marshalling, no wrapper library.
---

```axle
@link_name("getpid")
extern "C" fn getpid() : i32;

fn main() : i32 {
    Console::println(getpid());
    return 0;
}
```
