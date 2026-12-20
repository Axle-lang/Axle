---
label: Vectorise a dot product
file: dot.axle
notes:
  C: >-
    Immintrin intrinsics — and an #ifdef ladder per instruction set if you want portability.
  'C++': >-
    The same intrinsics; std::experimental::simd is, still, experimental.
  Rust: >-
    std::arch intrinsics behind unsafe and per-target feature gates.
  Go: >-
    Go has no SIMD in the language — you hand-write the kernel in assembly.
  Java: >-
    The Vector API works, once you accept an incubator module and its ceremony.
---

```axle
fn dot(a : f64[8], b : f64[8]) : f64 {
    let mut acc : f64x4 = f64x4::splat(0.0);
    acc = f64x4::load(a, 0).fma(f64x4::load(b, 0), acc);
    acc = f64x4::load(a, 4).fma(f64x4::load(b, 4), acc);
    return acc.sum();   // one binary, best instructions chosen at startup
}
```

```c
#include <immintrin.h>

double dot(const double *a, const double *b) {
    __m256d acc = _mm256_setzero_pd();
    acc = _mm256_fmadd_pd(_mm256_loadu_pd(a),     _mm256_loadu_pd(b),     acc);
    acc = _mm256_fmadd_pd(_mm256_loadu_pd(a + 4), _mm256_loadu_pd(b + 4), acc);
    double t[4];
    _mm256_storeu_pd(t, acc);
    return t[0] + t[1] + t[2] + t[3];
}
```

```cpp
#include <immintrin.h>

double dot(const double *a, const double *b) {
    __m256d acc = _mm256_setzero_pd();
    acc = _mm256_fmadd_pd(_mm256_loadu_pd(a),     _mm256_loadu_pd(b),     acc);
    acc = _mm256_fmadd_pd(_mm256_loadu_pd(a + 4), _mm256_loadu_pd(b + 4), acc);
    alignas(32) double t[4];
    _mm256_store_pd(t, acc);
    return t[0] + t[1] + t[2] + t[3];
}
```

```rust
use std::arch::x86_64::*;

unsafe fn dot(a: &[f64; 8], b: &[f64; 8]) -> f64 {
    let mut acc = _mm256_setzero_pd();
    acc = _mm256_fmadd_pd(_mm256_loadu_pd(a.as_ptr()),      _mm256_loadu_pd(b.as_ptr()),      acc);
    acc = _mm256_fmadd_pd(_mm256_loadu_pd(a[4..].as_ptr()), _mm256_loadu_pd(b[4..].as_ptr()), acc);
    let t: [f64; 4] = std::mem::transmute(acc);
    t[0] + t[1] + t[2] + t[3]
}
```

```go
// Go has no SIMD intrinsics. For AVX you
// write the kernel in Plan 9 assembly
// (dot_amd64.s) and link it — or accept
// the scalar loop and hope for the best.
```

```java
// jdk.incubator.vector:
static final VectorSpecies<Double> S = DoubleVector.SPECIES_256;

double dot(double[] a, double[] b) {
    var acc = DoubleVector.zero(S);
    for (int i = 0; i < 8; i += S.length())
        acc = DoubleVector.fromArray(S, a, i)
                          .fma(DoubleVector.fromArray(S, b, i), acc);
    return acc.reduceLanes(VectorOperators.ADD);
}
```
