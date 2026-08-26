---
file: libc.axle
title: 'Call C like it lives next door.'
note: >-
  A block names the library, the symbol is the name as written, and a plain fn becomes the one-machine-word pointer C expects. Raw memory stays inside unsafe — the only place the compiler lets it exist.
---

```axle
use std::ffi::libc::mem::{libc_malloc, libc_free};

extern "C" from "c" {
    fn qsort(base : ptr, n : i64, size : i64,
             cmp : extern "C" (ptr, ptr) => i32) : void;
}

/** The comparator C calls back into — one machine word, its own address. */
fn ascending(a : ptr, b : ptr) : i32 {
    unsafe { return *(a as ptr<i32>) - *(b as ptr<i32>); }
}

fn main() : i32 {
    let n : i64 = 5;
    let raw : ptr = libc_malloc(n * sizeof<i32>());
    defer libc_free(raw);

    unsafe {
        let xs : ptr<i32> = raw as ptr<i32>;
        let seed : i32[5] = [42, 7, 19, 3, 25];
        for (i of 0..5) {
            *((raw as i64 + (i as i64) * 4) as ptr<i32>) = seed[i];
        }
        qsort(raw, n, sizeof<i32>(), ascending);   // a named fn degrades here
        Console::println(*xs);                     // 3
    }
    return 0;
}
```
