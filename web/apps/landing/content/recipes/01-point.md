---
file: point.axle
title: 'You wrote new. It cost nothing.'
note: >-
  Escape analysis proves both points stay local and gives them stack slots — zero malloc, zero free.
---

```axle
fn main() : i32 {
    let a : Point = new Point(0, 0);   // proven non-escaping
    let b : Point = new Point(3, 4);   // -> stack slots
    Console::println(a.dist(b));
    return 0;                          // freed here, no malloc
}
```
