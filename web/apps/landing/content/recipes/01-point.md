---
file: point.axle
title: 'You wrote new. It cost nothing.'
note: >-
  A real class — fields, a constructor, a method — yet escape analysis proves both points stay local and hands them plain stack slots. Zero malloc, zero free, no GC.
---

```axle
class Point {
    x : f64,
    y : f64,

    constructor(x : f64, y : f64) {
        self.x = x;
        self.y = y;
    }

    pub fn dist(self, other : Point) : f64 {
        let dx : f64 = self.x - other.x;
        let dy : f64 = self.y - other.y;
        return (dx * dx + dy * dy).sqrt();
    }
}

fn main() : i32 {
    let a : Point = new Point(0.0, 0.0);   // proven non-escaping
    let b : Point = new Point(3.0, 4.0);   // → plain stack slots
    Console::println(a.dist(b));           // 5.0
    return 0;                              // freed here — no malloc, no GC
}
```
