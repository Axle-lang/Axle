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
optimiser:
  eyebrow: Inside the optimiser
  title: 'Safety you <span class="mark text-accent">stop paying for</span>.'
  lead: >-
    Safe code is supposed to cost you something. A bounds check on every access. An optional
    wrapped around every <code>get</code>. A length compared a million times inside a loop you
    already know is fine. Axle reads the guards you wrote — a loop bound, an
    <code>if (i &lt; len)</code>, a capacity that never moves — follows them through loops and
    across function calls, and removes what they make redundant. You annotate nothing. You give
    up nothing.
  points:
    - title: One check, three costs
      body: >-
        <code>list.get(i) ?? 0</code> looks like one comparison. It is three: the optional the
        callee wraps its answer in, your unwrap, and the check inside. All of it exists for a case
        the caller usually rules out — and when it does, all three go. What is left is the load,
        the same one <code>arr[i]</code> would have emitted.
    - title: Your containers, not just ours
      body: >-
        A program driving the standard library’s <code>ArrayList</code> compiles to
        <strong>zero</strong> bounds traps — its internal checks fall out of the invariants its
        own methods already maintain. The <code>RingBuffer</code> you wrote this morning gets the
        same treatment on the same terms. No blessed list of types, nothing to annotate.
    - title: And it knows when it can’t
      body: >-
        An index read out of another array cannot be proven — nothing in the program says what
        that value holds. Those keep their check, and your program stays correct. The optimiser
        never trades a guarantee for a benchmark.
  note: >-
    Pre-1.0, and conservative by construction: doubt always resolves to keeping the check. Where
    the proof isn’t there, your program runs exactly as it did.
  cta: How the proofs work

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
