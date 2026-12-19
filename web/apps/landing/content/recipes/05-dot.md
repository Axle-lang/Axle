---
file: dot.axle
title: 'Go wide without the #ifdefs.'
note: >-
  One kernel. The same binary runs AVX2+FMA on Haswell and an SSE2 fallback on older chips — chosen at startup.
---

```axle
fn dot(a : f64[8], b : f64[8]) : f64 {
    let mut acc : f64x4 = f64x4::splat(0.0);
    acc = f64x4::load(a, 0).fma(f64x4::load(b, 0), acc);
    acc = f64x4::load(a, 4).fma(f64x4::load(b, 4), acc);
    return acc.sum();
}
```
