---
title: "Concept index"
description: "Every Axle keyword, type, annotation and runtime guarantee on one page, each linked to the chapter that documents it — your quick lookup."
tags: ["reference", "index", "keywords", "glossary"]
---

# Concept index

Every Axle keyword, type, annotation, and runtime guarantee on
one page — with a link to the chapter that documents it. Use
this when you know the concept name but don't remember which
section covers it.

## Keywords and syntax

| Keyword / construct | Documented in |
|---|---|
| `let` (immutable binding) | [Language tour → Variables](./tour.md#variables) |
| `var` (writable binding) | [Language tour → Variables](./tour.md#variables) |
| `const` (file-scope constant) | [Language tour → Variables](./tour.md#variables) |
| `fn` (free function) | [Language tour → Top-level declarations](./tour.md#top-level-declarations) |
| `class` / `trait` | [Language tour → Top-level declarations](./tour.md#top-level-declarations) · [OOP recipe](../recipes/oop.md) |
| `class Foo extends Base : Trait` (base class, implemented traits) | [Traits in classes → Class header](../recipes/traits-in-classes.md#class-header-class-foo-extends-base--trait) |
| A trait as a type (`r : Reader`, `Reader[]`) | [Traits in classes → a trait name is a type](../recipes/traits-in-classes.md#a-trait-name-is-a-type) |
| Default trait method bodies | [Traits in classes → Default method bodies](../recipes/traits-in-classes.md#default-method-bodies) |
| `impl` blocks (a trait for a type declared elsewhere) | [Traits in classes → impl blocks](../recipes/traits-in-classes.md#impl-blocks-a-trait-for-a-type-declared-elsewhere) |
| `when T is Bound` (conditional method group) | [Traits in classes → when T is Bound](../recipes/traits-in-classes.md#when-t-is-bound-conditional-method-groups) · [Generics and traits](./generics-and-traits.md#conditional-methods--when-t-is-bound) |
| `<T : A + B>` generic bounds | [Generics and traits → Generic bounds](./generics-and-traits.md#generic-bounds--t--a--b) |
| `match` (value pattern match, exhaustive) | [Pattern matching](./pattern-matching.md) · [Language tour → Control flow](./tour.md#control-flow) |
| Patterns (literal, binding, range, or, struct, enum, `null`, `_`, const, guard) | [Pattern matching → The pattern kinds](./pattern-matching.md#the-pattern-kinds) |
| `match type T` (compile-time type switch) | [Language tour → Control flow](./tour.md#control-flow) · [Generics and traits → match type](./generics-and-traits.md#match-type-t--compile-time-type-switch) |
| `@derive(Eq, Ord, Hashable, ToString, Clone)` | [OOP recipe → @derive](../recipes/oop.md#derive-synthesised-boilerplate) · [Generics and traits → @derive](./generics-and-traits.md#derive--synthesised-boilerplate) |
| `=>` (the arm arrow in `match`, `match type`, lambdas) | [Language tour → Control flow](./tour.md#control-flow) |
| `(params) => expr` (lambda / closure), `(A) => R` (its type) | [Language tour → Lambdas](./tour.md#lambdas) |
| `enum` (named integer tags, backing type, payloads, methods) | [Enums](./enums.md) · [Language tour → Top-level declarations](./tour.md#top-level-declarations) |
| `pub` / `pub(crate)` / `pub(file)` / `pub(derived)` (visibility, on a field **and** a method; no marker = private on a class member, open on a struct or enum member) · `readonly` (member modifier) | [Language tour → Visibility and member modifiers](./tour.md#visibility-and-member-modifiers) |
| `static` **field** (one slot for the class, read `Class::FIELD`) · `field : T = v` on a class (initialiser) | [Language tour → Visibility and member modifiers](./tour.md#visibility-and-member-modifiers) |
| `constructor` / `drop()` (destructor) | [`Shared<T>` → Destructors](../memory/shared.md#destructors) |
| `static fn` (namespace-style method) | [FFI → static fn](../interop/ffi.md#static-fn--namespace-style-class-members) |
| `::` (static / module access — `Color::Red`, `Config::load`) | [Language tour → Operators](./tour.md#operators) · [Visibility and field modifiers](./tour.md#visibility-and-member-modifiers) |
| `struct` (value semantics) | [Language tour → Structs](./tour.md#structs--value-semantics) |
| `copy a` (a second, independent struct value) · `own a` (hand the value over) | [Structs: `copy` and `own`](../memory/structs-copy-and-own.md) |
| `clone()` on a class (how `copy` duplicates an object) | [Structs: `copy` and `own` → A class says how it is copied](../memory/structs-copy-and-own.md#a-class-says-how-it-is-copied) |
| `T { field }` (field shorthand) · `field : T = v` (default) · `..base` (spread) | [Language tour → Structs](./tour.md#structs--value-semantics) |
| `f(name: value)` (named argument) | [Language tour → Naming arguments at the call site](./tour.md#naming-arguments-at-the-call-site) |
| `(A, B)` tuple · `t.0` element access | [Language tour → Tuples](./tour.md#tuples--several-values-one-expression) |
| `let (a, b) = …` (destructuring binding) | [Language tour → Taking one apart](./tour.md#taking-one-apart) |
| `(w: T, h: U)` (named tuple positions) | [Language tour → Naming the positions](./tour.md#naming-the-positions) |
| `if` / `else if` / `while` / `do-while` / `for` / `match` | [Language tour → Control flow](./tour.md#control-flow) |
| Operators + compound assigns (`+=` … `??=` `&&=` `\|\|=`) | [Language tour → Operators](./tour.md#operators) |
| `as` (numeric cast) · `is` / `!is` (type test) | [Language tour → Operators](./tour.md#operators) |
| `break` / `continue` | [Language tour → Control flow](./tour.md#control-flow) |
| `try` / `catch` / `finally` / `throw` / `!` (error set — propagation is implicit) | [Language tour → Exceptions](./tour.md#exceptions) · [Error handling](../errors/error-handling.md) |
| `exception` (declare a throwable type) | [Language tour → Exceptions](./tour.md#exceptions) · [Error handling](../errors/error-handling.md) |
| `defer` | [Language tour → Deferred cleanup](./tour.md#deferred-cleanup) · [Memory model → defer](../memory/memory.md#defer-for-ad-hoc-cleanup) |
| `spawn` / `Future<T>` / `await` / `.isAlive()` | [Language tour → Concurrency](./tour.md#concurrency) · [Tasks and async → The two worlds](../concurrency/tasks-and-async.md#two-worlds) |
| `async fn` / `Future<T>` / `await` | [The async world](../concurrency/async.md) |
| `Thread::run(f, args…)` (create + start) / `Thread::create(f, args…)` then `t.run()` / `.join()` / `.isAlive()` | [Tasks and async → The third backing](../concurrency/tasks-and-async.md#the-third-backing--thread) |
| `Future::all` (join a `Future<T>[]`) | [The async world → Joining a set of futures](../concurrency/async.md#joining-a-set-of-futures-futureall) |
| `Async::sleep(ms)` (cooperative delay) | [The async world](../concurrency/async.md) |
| Coroutine (the state machine behind an `async fn`, and behind a `spawn` that needs no stack) | [How a coroutine works](../concurrency/coroutines.md) · [The async world](../concurrency/async.md) |
| Future (`Future<T>`, the one-shot handle on a result from `spawn`, `async fn` or `Future::all`) | [Futures and `await`](../concurrency/futures.md) · [Language tour → Reading the verb](./tour.md#reading-the-verb) |
| `await` (the one verb that waits for a `Future<T>`) | [Futures and `await`](../concurrency/futures.md) · [Language tour → Concurrency](./tour.md#concurrency) |
| `await t.timeout(ms)` (bounded wait; throws `TimeoutException` on expiry) | [Futures and `await`](../concurrency/futures.md) · [Async I/O → Timeouts](../concurrency/async-io.md#timeouts-on-any-async-io) |
| Timer (`spawn sleep(ms)`, or `Async::sleep(ms)` inside an `async fn`) | [Concurrency recipes → A timer beside other work](../recipes/concurrency.md#a-timer-beside-other-work) · [Numeric and time](../recipes/numeric-time.md) |
| `synchronized` block | [Conventions → Concurrency idioms](./conventions.md#concurrency-idioms) · [Concurrency primitives → When you actually need a lock](../concurrency/concurrency-primitives.md#when-you-actually-need-a-lock) |
| `use` (module import) | [Language tour → Modules and imports](./tour.md#modules-and-imports) · [Conventions → Modules and use](./conventions.md#modules-and-use) |
| `extern "C" fn` (import a symbol) | [FFI → extern "C" fn](../interop/ffi.md#extern-c-fn--link) |
| `extern "C" fn … { … }` (export a symbol) | [Exporting to C](../interop/exporting.md) |
| `extern "C" struct` / `class` (C layout) | [FFI → a layout you did not choose](../interop/ffi.md#extern-c-struct--extern-c-class--a-layout-you-did-not-choose) |
| `extern "C" (A, B) => R` (thin C function pointer) | [FFI → Callbacks](../interop/ffi.md#callbacks) |
| `extern "C" from "lib" { … }` (grouped imports) | [FFI → Grouping a file of bindings](../interop/ffi.md#grouping-a-file-of-bindings) |
| `sizeof<T>()` / `offsetof(T, field)` | [FFI → Measuring it](../interop/ffi.md#measuring-it) |
| `unsafe { ... }` block | [FFI → unsafe blocks](../interop/ffi.md#unsafe----blocks) |
| `new T(...)` | [Memory model](../memory/memory.md) |
| `share new T(...)` | [`Shared<T>` → Allocating](../memory/shared.md#allocating-a-sharedt) |
| `new T[n]` (a buffer of zeroed slots) | [Memory model → Allocating a buffer](../memory/memory.md#allocating-a-buffer-new-tn) |
| `unsafe { new unzeroed T[n] }` (slots left unwritten) | [Memory model → Skipping the clearing](../memory/memory.md#skipping-the-clearing-new-unzeroed) |
| `drop x;` (release by hand) | [Memory model → Releasing by hand](../memory/memory.md#releasing-by-hand-drop) |
| `share x`, `unshare s`, `downgrade s`, `upgrade w` | [Refcount and transitions](../memory/refcount-and-transitions.md) |

## Parameter prefixes

| Prefix | Meaning | Where |
|---|---|---|
| (none — borrowed) | Borrowed reference; the borrow cannot escape the call | [Memory model → Ownership keywords](../memory/memory.md#ownership-keywords-on-parameters) |
| `mut` | Mutable in place; ownership stays with caller | [Memory model → Ownership keywords](../memory/memory.md#ownership-keywords-on-parameters) |
| `own` | Consumes the value; caller can't use it after. A struct holding an array is passed `copy a` or `own a` | [Memory model → Ownership keywords](../memory/memory.md#ownership-keywords-on-parameters) · [Structs: `copy` and `own`](../memory/structs-copy-and-own.md#passing-a-struct-to-a-function) |

## Types

| Type | Documented in |
|---|---|
| Primitives (`i8`–`i64`, `u8`–`u64`, `f32`/`f64`, `bool`, `char`, `string`, `void`) | [Language tour → Primitive types](./tour.md#primitive-types) |
| `T[N]` (fixed-size array) | [Language tour → Primitive types](./tour.md#primitive-types) |
| `T[]` (dynamic array) | [Language tour → Primitive types](./tour.md#primitive-types) · [Collections recipe](../recipes/collections.md) |
| `Shared<T>` (refcounted) | [`Shared<T>` reference counting](../memory/shared.md) |
| `Future<T>` (a handle on a result — stackful from `spawn`, coroutine from `async fn`) | [Tasks and async → The two worlds](../concurrency/tasks-and-async.md#two-worlds) |
| `ptr<T>` / `ptr` (raw pointers) | [FFI → ptr](../interop/ffi.md#ptrt-and-ptr) |
| `(A, B)` / `(w: A, h: B)` (tuple, optionally named) | [Language tour → Tuples](./tour.md#tuples--several-values-one-expression) |
| Vector types `f32x8`, `i32x4`, … | [SIMD → Vector types](../vectorisation/simd.md#vector-types) |
| `T \| null` (nullable) | [Language tour → Nullable types](./tour.md#nullable-types) · [`Shared<T>` → Transitions](../memory/shared.md#owned--shared-transitions) |
| `?.` (safe navigation — the guard written inline) | [Language tour → Safe navigation](./tour.md#safe-navigation) |

## Annotations

| Annotation | Effect | Where |
|---|---|---|
| `@vectorize` / `@vectorize(width: N)` / `@vectorize(disable)` | Enable / pin / disable loop vectorisation | [SIMD → Auto-vectorisation](../vectorisation/simd.md#auto-vectorisation) · [Annotations](../vectorisation/annotations.md#vectorize) |
| `@unroll(N)` | Pin loop unroll factor | [SIMD → @unroll](../vectorisation/simd.md#unrolln) · [Annotations](../vectorisation/annotations.md#unrolln) |
| `@link(symbol = "symbol")` | Pin the C-side symbol when it differs from the Axle name — on an import *or* an export | [FFI → extern "C" fn + @link(symbol = …)](../interop/ffi.md#extern-c-fn--link) · [Exporting → Choosing the symbol name](../interop/exporting.md#choosing-the-symbol-name) |
| `@layout(packed)` | Refuse the padding in an `extern "C"` record — a wire format or on-disk header | [FFI → Measuring it](../interop/ffi.md#measuring-it) |
| `@upsert("probe" \| "slot_read" \| "slot_write" \| "lookup" \| "insert")` | Declare a container method's part, so lookup-then-insert fuses to one probe | [Loop and idiom rewrites → Upsert fusion](../internals/loop-and-idiom-rewrites.md#upsert-fusion--one-probe-where-the-source-spends-two) |
| `@float(fast \| strict \| contract)` | Per-function float semantics: allow reassociation, forbid it, or allow contraction only | [Annotations → `@float`](../vectorisation/annotations.md#floatfast--strict--contract) |
| `@inline(always)` / `@inline(never)` | Force a function into every caller, or keep it a call | [Annotations → `@inline`](../vectorisation/annotations.md#inlinealways--never) |
| `@heat(cold)` | Mark a function cold — never inlined, sized for size rather than speed | [Annotations → `@heat`](../vectorisation/annotations.md#heatcold) |
| `@target(os = …, arch = …)` | The declaration exists only on the listed targets | [Projects → When only one declaration differs](../getting-started/projects.md#when-only-one-declaration-differs) |

## Memory tiers

| Tier | When the compiler picks it | Documented in |
|---|---|---|
| **Stack** | Provably non-escaping `new T(...)` | [Memory model → Four tiers](../memory/memory.md#the-four-tiers) |
| **Arena** | Escapes its scope but not the function | [Memory model → Four tiers](../memory/memory.md#the-four-tiers) |
| **Heap (owned)** | Escapes the function with a single owner | [Memory model → Four tiers](../memory/memory.md#the-four-tiers) |
| **Shared** (opt-in) | You wrote `share new T(...)` or the binding type is `Shared<T>` | [`Shared<T>`](../memory/shared.md) |
| **No allocation** | An owned child provably living and dying with its parent is folded into it | [Memory placement → The cheapest tier is no allocation at all](../optimisations/memory-placement.md#the-cheapest-tier-is-no-allocation-at-all) |

## SIMD operations

| Operation | Surface form | Where |
|---|---|---|
| Broadcast scalar to all lanes | `Tx<L>::splat(v)` | [SIMD → Operations](../vectorisation/simd.md#operations) |
| Literal-list constructor | `Tx<L>(v0, v1, …)` | [SIMD → Construction](../vectorisation/simd.md#construction) |
| Typed load / store | `Tx<L>::load(buf, i)` (producer) / `v.store(buf, i)` | [SIMD → Operations](../vectorisation/simd.md#operations) |
| Fused multiply-add | `a.fma(b, c)` | [SIMD → Operations](../vectorisation/simd.md#operations) |
| Horizontal reductions | `v.sum()` / `v.max()` / `v.min()` | [SIMD → Operations](../vectorisation/simd.md#operations) |
| Masked blend | `Tx<L>::select(mask, a, b)` | [SIMD → Operations](../vectorisation/simd.md#operations) |
| Lane permutation | `v.shuffle(indices)` | [SIMD → Operations](../vectorisation/simd.md#operations) |
| Lane equality | `a.eq(b)` | [SIMD → Operations](../vectorisation/simd.md#operations) |
| Lane ordering | `a.lt(b)` / `a.gt(b)` | [SIMD → Operations](../vectorisation/simd.md#operations) |
| Movemask | `v.movemask()` | [SIMD → Operations](../vectorisation/simd.md#operations) |
| Unsigned lanes | `u8x16` / `u32x4` … (`umax` / `udiv` semantics) | [SIMD → Unsigned lanes](../vectorisation/simd.md#unsigned-lanes) |
| Vector arithmetic | `a + b`, `a - b`, `a * b`, `a / b`, `a % b` | [SIMD → Operations](../vectorisation/simd.md#operations) |
| Vector bitwise and shifts | `a & b`, `a \| b`, `a ^ b`, `~a`, `v << n`, `v >> n`, `v >>> n` | [SIMD → Bitwise and shift operators](../vectorisation/simd.md#bitwise-and-shift-operators) |

## Standard library — by topic

| Topic | Module(s) | Recipe |
|---|---|---|
| Lists / maps / sets | [`std/collections`](../stdlib/reference/collections.md) | [Collections](../recipes/collections.md) |
| Exception classes | [`std/lang`](../stdlib/reference/lang.md) | [Error handling](../errors/error-handling.md) |
| Math + PRNG | [`std/numeric/math`](../stdlib/reference/numeric_math.md), [`std/numeric/random`](../stdlib/reference/numeric_random.md) | [Numeric and time](../recipes/numeric-time.md) |
| Time / date / sleep | [`std/time`](../stdlib/reference/time.md), [`std/time/datetime`](../stdlib/reference/time_datetime.md) | [Numeric and time](../recipes/numeric-time.md) |
| Strings, parsing, JSON, regex, hashing | [`std/text`](../stdlib/reference/text.md) and submodules | [Strings and text](../recipes/strings-text.md) |
| File I/O, paths | [`std/io`](../stdlib/reference/io.md), [`std/io/path`](../stdlib/reference/io_path.md) | [Files and I/O](../recipes/io-files.md) |
| TCP / HTTP / DNS | [`std/net`](../stdlib/reference/net.md), [`std/net/dns`](../stdlib/reference/net_dns.md) | — |
| Process, env, sysinfo, args, log | [`std/sys`](../stdlib/reference/sys.md) and submodules | [CLI tools and system](../recipes/cli-system.md) |
| Locks / atomics / channels | [`std/concurrent`](../stdlib/reference/concurrent.md) | [Concurrency primitives](../concurrency/concurrency-primitives.md) |
| libc FFI helpers (`sqrt`, `malloc`, …) | [`std/ffi/libm`](../stdlib/reference/ffi_libm.md), [`std/ffi/libc/mem`](../stdlib/reference/ffi_libc_mem.md) | [FFI](../interop/ffi.md) |
| `Console` typed I/O | [`std/lang`](../stdlib/reference/lang.md) | every recipe uses it |

## Error code ranges

| Range | Concern | Where |
|---|---|---|
| `E0001`–`E0021` | Typing, shape, naming, arity, unreachable code | [Reading compiler errors](../errors/errors.md#code-ranges) |
| `E0281` | Ownership declaration (`mut` never mutated) | [Reading compiler errors](../errors/errors.md#code-ranges) |
| `E0293`–`E0294` | Bounds analysis | [Reading compiler errors](../errors/errors.md#code-ranges) |
| `E0501`–`E0506` | Ownership flow lattice (use-after-move, double move, use after free) | [Reading compiler errors](../errors/errors.md#code-ranges) |
| `E0509`–`E0510` | Concurrency (`spawn` borrow, a handle consumed twice) | [Reading compiler errors](../errors/errors.md#code-ranges) |
| `E0511` | `Closeable` local left open on some path | [Reading compiler errors](../errors/errors.md#code-ranges) |
| `E0517` | `for … of` iterable that is not a range, an array, or an iteration protocol | [Reading compiler errors](../errors/errors.md#code-ranges) |
| `E0740` | A constructor may leave a non-nullable heap field unassigned, or a class with such a field has no constructor | [Structs & value semantics](./tour.md#structs--value-semantics) |
| `E0743`–`E0744` | `Struct { … }` literal omitting a field, or naming one twice | [Reading compiler errors](../errors/errors.md#code-ranges) |
| `E0745` | Argument label not matching the parameter at its position | [Language tour → Naming arguments](./tour.md#naming-arguments-at-the-call-site) |
| `E0747` | `..base` of the wrong struct type | [Reading compiler errors](../errors/errors.md#code-ranges) |
| `E0720` | File-scope `const` or `static` field whose initialiser is not a constant expression (a call, a cycle) | [Language tour → Variables](./tour.md#variables) |
| `E0761` | `==` on a struct, tuple, array or SIMD vector | [Language tour → Operators](./tour.md#operators) |
| `E0780`–`E0786`, `E0800` | impl-block diagnostics (generic trait, unknown/missing/duplicate method, duplicate target, a target declared here or not concrete, a bare call two traits answer, a trait of another crate) | [Generics and traits → impl blocks](./generics-and-traits.md#impl-blocks--giving-a-trait-to-a-type-declared-elsewhere) |
| `E0801`–`E0803` | a method that names its trait (`fn Shape::v`): a trait the type does not declare, one plain method for two traits sharing a name, a trait redeclaring an inherited method with another signature | [Generics and traits → two traits, one method name](./generics-and-traits.md#two-traits-one-method-name--traitmethodvalue) |
| `E0772` | `===` / `!==` on a value rather than a reference | [Language tour → Operators](./tour.md#operators) |
| `E0601` | Generic bound not satisfied at instantiation site | [Generics and traits → bounds](./generics-and-traits.md#generic-bounds--t--a--b) |
| `E0700`, `E0701`, `E0705` | Unimplemented features: a lambda capturing `self` or nested in a capturing lambda (E0700), an `async { … }` block (E0701), a nested type declaration (E0705). `E0702`–`E0704` are unused | [Language tour → Lambdas](./tour.md#lambdas) · [Limits / Uncabled](./tour.md#limits--uncabled) |
| `E0707` | Raw-pointer op (deref / `i64 ↔ ptr<T>` cast) outside an `unsafe { }` block | [FFI — unsafe blocks](../interop/ffi.md) |
| `E0708` | `getUnchecked` / `setUnchecked`, or an unchecked word access, outside an `unsafe { }` block | [FFI — unchecked array access](../interop/ffi.md) |
| `E0787` | `new unzeroed T[n]` outside an `unsafe { }` block | [Reading compiler errors](../errors/task-and-memory-diagnostics.md#e0787--new-unzeroed-outside-an-unsafe-block) |
| `E0763` | A word access whose buffer is not a byte-array variable or field | [FFI — word access](../interop/ffi.md) |
| `E0710`–`E0713` | `spawn` dispatch | [Reading compiler errors](../errors/errors.md#code-ranges) |
| `E0719`, `E0721`–`E0726`, `E0728`–`E0729`, `E0767`, `E0769` | Concurrency verbs + async structural gates + handle portability + an `async fn` reaching a frame that parks + a task outliving a value it borrows | [Reading compiler errors](../errors/errors.md#code-ranges) |
| `E0738`–`E0739` | `Future::all` operand and arity | [The async world → Joining a set of futures](../concurrency/async.md#joining-a-set-of-futures-futureall) |
| `E0714`–`E0718` | SIMD method dispatch | [SIMD → Errors](../vectorisation/simd.md#errors-you-might-see) |

## Editor and tooling

| Topic | Where |
|---|---|
| VS Code extension — install, features, status bar, tasks | [Editor support → VS Code](../getting-started/editor.md#vs-code) |
| Customising semantic-token colours | [Editor support → Customising colours](../getting-started/editor.md#customising-colours) |
| Built-in editor snippets (`fn`, `class`, `try`, …) | [Editor support → Snippets](../getting-started/editor.md#snippets) |
| `axle build` / `run` / `check` / `bench` as one-click tasks | [Editor support → Tasks](../getting-started/editor.md#tasks) |
| Driving `axle-lsp` from non-VS-Code editors | [Editor support → Other editors](../getting-started/editor.md#other-editors) |

## Compiler optimisations

These pages explain what the compiler does to your code without
changing its observable behaviour — each lives next to the
feature it backs:

| Optimisation | Where |
|---|---|
| The map of what the compiler optimises (and what it won't) | [Optimisations](../optimisations/README.md) |
| Memory placement — the stack > arena > refcount > heap ladder | [Memory placement](../optimisations/memory-placement.md) |
| Field inlining and alignment packing — one allocation instead of two, no padding between fields | [Memory placement → The cheapest tier is no allocation at all](../optimisations/memory-placement.md#the-cheapest-tier-is-no-allocation-at-all) |
| Counting a run's allocations (`--alloc-stats`) | [Memory placement → Counting what actually ran](../optimisations/memory-placement.md#counting-what-actually-ran) |
| Bounds-check elimination (between-variable + interprocedural) | [Bounds-check elimination](../optimisations/bounds-checks.md) |
| Escape analysis (stack / arena promotion) | [Escape analysis and promotion](../memory/escape-and-promotion.md) |
| Arithmetic strength reduction — constant/pow2 divide, hoisted divisor, guard elision | [Arithmetic strength reduction](../optimisations/arithmetic.md) |
| `memset` / `memcpy` loop recognition, per-value range bounds elision, `abs` idiom, peepholes, dead-code elimination | [Loop and idiom rewrites](../internals/loop-and-idiom-rewrites.md) |
| Upsert fusion — a container's lookup-then-insert collapsed to one probe | [Loop and idiom rewrites → Upsert fusion](../internals/loop-and-idiom-rewrites.md#upsert-fusion--one-probe-where-the-source-spends-two) |
| Inline decisions + tail-call detection | [Inlining and tail calls](../internals/inlining-and-tail-calls.md) · [Inlining, tail calls, and whole-program merge](../optimisations/inlining-and-lto.md) |
| Whole-program merge (stdlib + hot runtime leaves into your module) | [Runtime and stdlib inlining](../internals/runtime-inlining.md) |
| LLVM attributes / metadata the compiler stamps (`noalias`, `!tbaa`, `!range`, fast-math) | [What the compiler tells LLVM](../optimisations/llvm-attributes.md) |
| `Shared<T>` header, atomic ordering, `share` / `unshare` | [Refcount and transitions](../memory/refcount-and-transitions.md) |
| `throw` / `catch` dispatch model | [Exception dispatch](../errors/exception-dispatch.md) |
| CPU-level multi-versioning for FMA / reductions | [SIMD CPU dispatch](../vectorisation/simd-cpu-dispatch.md) |

## See also

- [Language tour](./tour.md) — every surface form in one pass
- [Pattern matching](./pattern-matching.md) — `match` and every pattern kind in depth
- [Enums](./enums.md) — variants, payloads, methods, trait implementation
- [Generics and traits](./generics-and-traits.md) — the type-system surface
- [Conventions](./conventions.md) — idiomatic Axle
- [Recipes](../recipes/README.md) — patterns by task
