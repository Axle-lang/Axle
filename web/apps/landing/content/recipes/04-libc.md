---
file: libc.axle
title: 'Call C like it lives next door.'
note: >-
  A block names the library, the symbol is the name as written, and a plain fn becomes the one-machine-word pointer C expects. Raw memory stays inside unsafe — the only place the compiler lets it exist.
---

```axle
extern "C" from "c" {
    fn qsort(base : ptr, n : i64, size : i64,
             cmp : extern "C" (ptr, ptr) => i32) : void;
}

/** The comparator C calls back into — one machine word. */
fn ascending(a : ptr, b : ptr) : i32 {
    unsafe {
        let pa : ptr<i32> = a as ptr<i32>;
        let pb : ptr<i32> = b as ptr<i32>;
        if (*pa < *pb) { return 0 - 1; }
        if (*pa > *pb) { return 1; }
        return 0;
    }
}

fn main() : i32 {
    let xs : i32[5] = [42, 7, 19, 3, 25];

    unsafe {
        // A named fn captures nothing and throws nothing, so it
        // degrades to the one-word pointer C's argument wants.
        qsort((&xs[0]) as ptr, 5, sizeof<i32>(), ascending);
    }

    Console::println(xs[0]);   // 3 — C sorted it in place
    return 0;
}
```
