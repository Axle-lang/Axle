---
file: shape.axle
title: 'A choice the compiler checks.'
note: >-
  An enum names the cases; match destructures the payload and proves every case is handled. Drop a branch and it won't compile — no fall-through, no forgotten default.
---

```axle
enum Shape {
    Circle(i32),
    Rect(i32, i32),
    Empty,
}

fn area(s : Shape) : i32 {
    return match s {                  // exhaustive — checked at compile time
        Shape::Circle(r) => r * r * 3,
        Shape::Rect(w, h) => w * h,
        Shape::Empty => 0,
    };
}

fn main() : i32 {
    Console::println(area(Shape::Rect(4, 5)));   // 20
    return 0;
}
```
