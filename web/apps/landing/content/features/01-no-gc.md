---
icon: stack
title: Memory in four tiers
---

Every value goes to the stack, an arena, the heap, or a refcounted Shared<T> — the tier chosen by escape analysis, with no lifetime annotations to write.
