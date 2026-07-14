---
hero:
  kicker: 'Because comfortable code should never cost you <span class="uline">performance</span>.'
  title: 'Low-level control,<br /><span class="mark text-accent">high-level</span> code.'
  lead: >-
    Write classes and generics the way you would in Kotlin or Swift. The compiler quietly
    decides whether each value lives on the stack, in an arena, on the heap, or behind a
    refcount — and frees it for you. No garbage collector. No lifetime annotations. No ceremony.
  install: 'curl -fsSL https://axle-lang.dev/install.sh | sh'
  ctaPrimary: Get started
  ctaSecondary: Browse the stdlib
why:
  eyebrow: Why Axle
  title: 'High-level code, <span class="mark text-accent">nothing hidden</span>.'
cta:
  kicker: 'You’ve seen the tricks — now <span class="uline">run them</span> yourself.'
  title: 'Write it high-level.<br />Ship it native.'
  lead: >-
    Pre-1.0 and moving fast. Install the toolchain and write your first program in a couple
    of minutes.
  ctaPrimary: Read the guide
  ctaRepo: GitLab
bench:
  eyebrow: Benchmarks
  title: Every optimisation level, measured.
  note: >-
    Compile- and run-time peak RAM, CPU time, wall-clock and binary size across -O0…-O3 —
    straight from axle bench.
roadmap:
  eyebrow: Roadmap
  title: 'Shipped is the floor, <span class="mark text-accent">not the ceiling</span>.'
  lead: >-
    Axle is pre-1.0 and the core is solid. These land after the first stable release — each
    one an extension of the same idea, not a rewrite of it.
  items:
    - title: GPU compute, first-class
      body: The same native treatment SIMD gets today — kernels the compiler checks, not a bolted-on API.
    - title: A macro system
      body: Compile-time metaprogramming in the spirit of Rust’s, for the boilerplate no optimiser should have to see.
    - title: A dynamic runtime
      body: Load and run <code>.axle</code> modules at runtime — plugins and scripting on top of the same toolchain.
    - title: WebAssembly target
      body: A limited <code>--target wasm</code> mode, so the same source runs in the browser.
    - title: Annotations
      body: Declarative metadata in the Java / TypeScript style, read by tooling and codegen alike.
    - title: Inline LLVM IR
      body: Drop hand-written LLVM IR into a function — read and injected straight by codegen when you need the last word.
    - title: A unit-test framework
      body: Tests as a first-class language construct, not a convention bolted on the side.
seo:
  title: 'Axle — low-level control, high-level code'
  description: >-
    Axle is a statically-typed language that compiles to native machine code: high-level
    class-based ergonomics, C-class performance, and memory safety without a garbage
    collector — ownership checked by the compiler, with no lifetime annotations.
---
