---
icon: cpu
title: First-class SIMD
---

Real vector types — f64x4, f32x8 — with .fma() and .sum(). One binary probes the CPU at startup and runs AVX2+FMA, or an SSE2 fallback on older chips.
