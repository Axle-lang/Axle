---
icon: cpu
title: First-class SIMD
---

Real vector types — **f64x4**, **f32x8** — with fused multiply-add and horizontal sums. One binary probes the CPU at startup and runs ==the widest instructions it has==, with a safe fallback on older chips.
