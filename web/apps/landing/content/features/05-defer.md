---
icon: timer
title: The compiler hand-tunes
---

Copy loops become **memcpy**, math loops **auto-vectorise**, tail calls become plain loops — Axle does this ==before LLVM even runs==, handing the backend code that already arrives optimised.
