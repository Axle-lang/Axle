---
title: "Reading compiler errors"
description: "The five rules behind Axle's compiler diagnostics — no jargon, always a hint, always the source — that make error messages easy to scan and fix."
tags: ["errors", "diagnostics", "compiler", "troubleshooting"]
---

# Reading compiler errors

Axle's compiler is built around five rules for error messages.
Knowing them up front makes the messages much easier to scan.

**What this page covers:** the shape of one diagnostic and how to read it ·
severity · the error-code ranges by concern · a worked example for each of
the codes you meet first · what to do when a message is not enough.

## The five rules

1. **No jargon.** "type mismatch" is rendered as "the variable
   expects `i32`, but you gave it a `string`".
2. **Errors carry a hint.** Whenever there is a concrete fix to
   point to, a `Help:` line spells it out.
3. **Always with source context.** A snippet of your code with
   coloured arrows pointing at the relevant span.
4. **One root cause = one message.** The compiler suppresses
   cascading downstream errors so you only fix one thing at a
   time.
5. **Plain prose.** Not "expected expression, got SemicolonToken"
   but "missing value before the `;`".

## Anatomy

Every diagnostic has the same shape. Here is a **real** one, produced by
reaching a `static fn` with `.` instead of `::` (line 1 of the file
declares `class Temp { static fn boiling() : f64 { return 100.0; } }`):

```
[E0027] Error: static member `boiling` on `Temp` must be reached with `::`, not `.`
   ╭─[main.axle:2:33]
   │
 2 │ fn main() : i32 { let b : f64 = Temp.boiling(); return 0; }
   │                                 ───────┬──────
   │                                        ╰──────── static member `boiling` on `Temp` must be reached with `::`, not `.`
   │
   │ Help: Write `Temp::boiling(...)`. The `.` operator is for instance
   │       members; class / utility statics use the `::` path.
───╯
```

Read it top to bottom:

- **`[E0027] Error:`** — the **stable error code** and severity, then the
  one-line message. Plain language, no jargon (rules 1 & 5). The code
  (`E0027`) is what you search for; it never changes between releases.
- **`╭─[main.axle:2:33]`** — the **primary span**: file, line, column
  (rule 3). This is where to look first.
- **The underline (`──┬──`) and its label** point at the exact source that
  triggered the error and restate the problem right where your eye already
  is — you don't cross-reference the message against a line number.
- **`Help:`** — the **hint** (rule 2): the concrete fix, copy-paste-ready
  when possible.

When an error relates **two** locations — a declaration and a conflicting
use, say — the diagnostic carries a second labelled span, so you see both
ends of the problem without scrolling.

## Severity

| Severity   | Effect                                                  |
|------------|---------------------------------------------------------|
| `error`    | Blocks compilation. The binary won't be produced.       |
| `warning`  | Compilation proceeds; flagged at the end of the report. |
| `note`     | Pure information attached to a primary diagnostic.      |

Today the compiler emits only `error`; the `warning` and `note`
severities are reserved for future passes.

## Multiple errors

The compiler **never bails on the first error**. The pipeline
runs to completion at each phase, collects every error it finds,
and prints them together. If you fix the first one and the rest
disappear, that's the cascade suppression working — the first
was the true root cause.

## Code ranges

The catalogue is organised by concern, not by phase:

| Range          | Concern                                                                           |
|----------------|-----------------------------------------------------------------------------------|
| `E0001`–`E0021` | Typing, shape, naming, arity, unreachable code, an unhandled exception (`E0005`), literal integer division by zero (`E0019`), an unrecognised declaration annotation (`E0011`), and a known one on a declaration it does not concern (`E0012`) |
| `E0009`, `E0014`–`E0018` | A bare `return;` in a function that returns a value (`E0009`); a type name that is not registered (`E0014`); a method (`E0015`) or a field (`E0016`) the type does not declare; a `Namespace::name` path whose namespace resolves to nothing (`E0017`); a callee that is not a function, method or builtin (`E0018`) |
| `E0026`, `E0029`–`E0030` | Trait conformance: a class that claims a trait but lacks one of its methods (`E0026`), a method whose signature differs from the trait's (`E0029`), a method called through a trait-typed receiver that the trait does not declare (`E0030`) |
| `E0028` | A crate item named through a dependency that exists but is not `pub` |
| `E0033`         | A class named in a `:` list, which lists the traits a type implements. Write the base class with `extends`: `class Sprite extends Node : Renderable` |
| `E0034`         | A plain `new T(...)` (owned, no refcount header) put into a `Shared<T>` slot (binding, store, return, argument, field or payload) |
| `E0036`–`E0038` | A cross-crate item that does not exist in the named dependency (`E0036`), signed and unsigned integers mixed in one operation (`E0037`), unary `-` on an unsigned integer (`E0038`) |
| `E0039`         | `share` / `unshare` on a payload with no class beneath its pointer wrappers — a primitive has no fields to copy behind a refcount header — or an ownership verb given an operand of the wrong tier (`unshare` of an owned object, `share` of a `Shared<T>`) |
| `E0040`–`E0041` | `super(...)` in a class that declares no base class (`E0040`), or where no class up the base chain declares a constructor (`E0041`) — only a constructor written on a class is reachable |
| `E0281`         | Ownership declaration — a `mut` parameter declared but never mutated. (`own` consumed twice is caught by the branch-aware flow lattice, `E0501`; `E0282` is retired — its variant was removed, and no diagnostic emits it.) |
| `E0283`         | A read-only `self` receiver or parameter is mutated — a field or element write, a call to a `mut self` / `own self` method, or the parameter passed to a `mut` parameter, through one declared without `mut`. It holds for every type: a struct, a class, an array, a `Shared<T>` |
| `E0292`         | `@vectorize(width: N)` requests a lane width the compiling machine cannot execute (`N` exceeds the host CPU's maximum lane count, whichever `--target` is given) |
| `E0293`–`E0294` | Bounds analysis (compile-time index out of bounds, negative index)                |
| `E0501`–`E0506` | Ownership flow lattice: `E0501` (a value consumed on one path and read after, or consumed twice, or the variable of a `for … of` over a collection read after a call that modifies that collection — including an enum value whose payload a `match` binder moved out), `E0504` (an `own` argument transferred out of a binding the caller only borrowed), `E0505` (a conditional consume, then a read), `E0506` (a read after `drop`: of a binding, of a field or constant-index slot, or of an alias of one; or a `drop` that covers only some paths, which would leave the other path leaking). `E0503`, `E0507` and `E0508` are reserved. `E0502` flags a field's value handed to a new owner, directly or through a local bound from the field, while the object it was read out of still releases that field at teardown — two owners of one allocation, released twice; it points at the transfer, and a read of the vacated field afterwards is `E0501` |
| `E0509`–`E0510` | Concurrency (a launch handed a borrowed object or the address of a local; a handle consumed twice, by `await`, `.timeout(ms)` or `await all` — through a copy, an array element, or a function that awaits its parameter) |
| `E0511`         | A `Closeable` local, or an `own` parameter, that some path ends without a `close()` — a `return`, a `break` / `continue` leaving its block, or the end of its block. Close it with `try (f : T = …) { … }` or `defer f.close();` |
| `E0513`         | A `borrowed` / `mut` reference — or an owning field read out of one, like `m.store` — escapes its owner: returned from the function, or stored into a field, an array element, or through a pointer (only `own` / `Shared<T>` may outlive the call) |
| `E0514`         | `drop p`, `drop p.field` or `drop p[0]` where `p` is a parameter the callee only borrowed — the caller still owns the buffer and releases it too, so the callee's call is a double free |
| `E0517`         | `for … of` iterable that is not a `Range<T>` (written in the header or held in a value), an array, or an iteration protocol |
| `E0521`         | `share x` of a value the function does not own whole: a parameter it only borrows (`n : T`, `mut n : T`, a `self` / `mut self` receiver), a local naming such a parameter's object or held inside another one (`let c = o.child;`), a field or an element. Whatever still holds the object would release it a second time. Declare the parameter `own n : T` (`own self`), or share a fresh object with `share new …`. Also `unshare s` where `s` is a parameter (`own` included), a field or an element: its holder releases that reference too. Unshare the handle in the caller, or copy it into a local first |
| `E0520`, `E0522` | *(not minted)* a double `share` has no code of its own (a double consume is `E0501`); a shared array is refused under `E0766` |
| `E0526`         | *(reserved, not emitted)* dynamic-array alias origin — an origin the cleanup pass cannot resolve is absorbed conservatively; no diagnostic is raised |
| `E0601`–`E0610` | Generics and traits — an unsatisfied bound (`E0601`), a selected `match type` `unsupported` arm (`E0602`), a generic free-function type argument that cannot be inferred (`E0603`), an owned / heap element in a generic collection (`E0604`), a trait with no implementor used as a value type (`E0605`), a class leaning on a trait default without an explicit `implements` (`E0606`), type arguments on a non-generic function (`E0608`), a throwable implementing a trait (`E0609`), a stdlib handle class implementing a trait (`E0610`). (`E0607` is a reserved slot, never emitted.) |
| `E0740`         | A non-nullable reference field (`Shared<T>`, `Weak<T>`, an owned object, an array, a `string`) that construction may leave unassigned — including a class that declares no constructor at all. Assign it, or declare it `T \| null` |
| `E0741`         | `ClassName { … }` brace-initialisation applied to a class — it carries a runtime type tag and a constructor, so build it with `new ClassName(...)` |
| `E0742`         | A class whose base field layout could not be resolved, so the derived class cannot be laid out — declare or import the base before the class that extends it |
| `E0743`–`E0744` | A `Struct { … }` literal that omits a field, or names one twice                   |
| `E0745`         | An argument label that does not match the parameter it is written in front of     |
| `E0747`         | A `..base` spread of the wrong struct type (`E0746` is retired — a class field's default now runs in the constructor) |
| `E0748`         | A function that cannot become a thin C function pointer — it captures, it can throw, or it is `async`. The message says which of the three |
| `E0749`–`E0750` | An `extern "C"` record whose fields have no C representation, or an `extern "C"` class with a subclass (the RTTI header would shift every offset) |
| `E0751`         | `@layout(packed)` on a record that is not `extern "C"` — nothing outside the program reads those bytes, so the padding costs nobody anything |
| `E0752`         | `sizeof<T>()` / `offsetof(T, f)` on a type whose layout is not promised. Declare it `extern "C"` to make its size a contract rather than a decision |
| `E0753`         | An exported `extern "C" fn` naming a type the other side cannot build or read — a `string`, a class, a `Shared<T>`, or a record passed **by value** |
| `E0764`         | A binding to a symbol the Axle runtime already declares (`malloc`, `free`, …) whose parameter count, a parameter or its return contradicts that declaration |
| `E0754`–`E0755` | `let (a, b) = …` on a non-tuple, `for ([a, b] of range\|array)` (a name list needs an iterator returning tuples), or a name list that does not cover the tuple |
| `E0756`         | A `use` path whose leaf is not exported by the module the path names — the message gives the symbol's real home, or a spelling hint when nothing declares it anywhere |
| `E0757`         | A `@target(...)` predicate that cannot be read — an unknown axis, a value that axis does not have, a positional argument, or a `feature` gate |
| `E0758`         | A class declaring a `static fn` and an instance method under one name at the same arity — `C::m(args)` builds a receiver and calls the instance one, so the static body is unreachable |
| `E0759`         | `Template::method(...)` on a generic class given no type arguments — only an instantiation carries bodies |
| `E0760`         | A `struct` field default the expression alone does not settle (a name, a call) — the default is lowered at each literal's site, so it would mean different things in different functions |
| `E0700`–`E0705` | Unimplemented language features (an `async` lambda, a lambda referencing `self`, or a nested capturing lambda; an `async { }` expression; a nested type declaration — and a `let` or `use` in a position that takes one statement is refused the same way, E0705). Non-async lambdas lower fully — see [Lambdas](../language/tour.md#lambdas). `E0702` and `E0703` are unused slots in this range, never emitted |
| `E0707`         | Raw-pointer operation outside `unsafe` — a `ptr<T>` dereference or an `i64 ↔ ptr<T>` cast must sit inside an `unsafe { … }` block |
| `E0708`         | `getUnchecked` / `setUnchecked`, or an unchecked word access (`getU32BEUnchecked`, …), outside an `unsafe { … }` block — the bounds guard is skipped, so the block is where that is signed for |
| `E0709`         | A trait-typed field whose trait has a genuine class implementer — the field's ownership qualifier is dropped in lowering, so a class stored in it would leak |
| `E0710`–`E0713` | `spawn` dispatch — ABI mismatch, stdlib handle method, handle constructor, non-supported call shape |
| `E0714`–`E0718` | SIMD vector method dispatch — unknown method (or the static spelling of an instance op), wrong arity, wrong arg type (a shuffle index out of range, a conversion breaking its width rule), literal lane mismatch, wrong-lane-family op (`fma` on integer lanes, an integer-only op on float lanes, `abs` on unsigned lanes) |
| `E0727`         | Retired — a 64-lane `movemask` answers an `i64` |
| `E0719`         | Wrong concurrency verb — `.join()` on a `Future<T>`, which is consumed with `await`, or `await` on a `Thread`, which is consumed with `.join()`. Refused at compile time, in both directions |
| `E0720`         | Top-level `const` / `let` with a missing or non-constant initialiser (the initialiser must be a literal, an operator over constants or the name of another constant; a call or a cycle is refused) |
| `E0721`–`E0726` | Async structural gates inside an `async fn` body — `await` in a loop / in `defer`-`try`-`synchronized`, `async fn main`, arena use, async fn without any suspension point. (`E0724`, once `spawn` of an `async fn`, is retired — that composition is supported.) |
| `E0728`–`E0729` | `await` of a non-`Future` value; `spawn` / `await` / `t.timeout(ms)` of a result type that cannot ride the uniform handle, or a `Future<T>` handed to `spawn` / `Thread::run` |
| `E0730`–`E0734` | Lambdas and closures — uninferable parameter, non-scalar capture, write to a capture, a capturing closure into `spawn` (directly or in a field of a value handed to it) or live across an `await` (`E0734`) |
| `E0738`–`E0739` | `Async::all` / `await all` — operand is not a `Future<T>[]`; wrong argument count |
| `E0735`–`E0737` | Array spread and concat — a `...` outside an array literal (`E0735`); an operand that is not a `T[]` (`E0736`); a copy of a `T[]` whose elements own a resource, which would create two owners (`E0737`) |
| `E0007`, `E0020`, `E0022`–`E0025`, `E0280`, `E0503`, `E0507`, `E0508`, `E0512`, `E0702`, `E0703`, `E0724`, `E0746`, `E0768` | *(reserved, retired or never minted)* — the numbers are held so that no id is reused for a different subject; the compiler emits none of them |
| `E0761`         | `a == b` on a type with no equality — a `struct`, an enum with a payload or a class without `equals`, a tuple, a fixed-size `T[N]`, a SIMD vector, a function value. `@derive(Eq)` the type, compare the parts, or use `===` for identity |
| `E0762`         | An allocation whose compile-time element count describes no buffer — negative, or too large for the addressable size. Clamp the count, or allocate fewer elements |
| `E0763`         | A word access (`getU32BE`, `setU16LE`, …) whose buffer is not a `u8[]` / `i8[]` named by a variable or field. Pass a byte array, or bind a computed one to a local first |
| `E0765`         | A field of `self` handed to a new owner (`new Holder(self.store)` into an `own` parameter) while `self` still owns it — both would release it |
| `E0766`         | A shared array the language cannot hold: `share` of an array allocated earlier (write `share new T[n]`), elements that own something or hold a SIMD vector wider than 16 bytes, or `unshare` on one |
| `E0767`         | An `async fn` body that reaches an ordinary function whose frame parks — at an `await`, or in a wait on a channel, a lock, a latch, a semaphore, a `Thread.join`, a blocking socket call, a blocking name lookup, the prelude `sleep(ms)` or `Process.waitFor` — its own, one of a function it calls at any distance, or a class constructor it runs through `new T(…)`, or a `drop()` the compiler runs at a scope exit; that enters `synchronized`; or that calls a target the compiler cannot name, such as a function value. Reach the work through `spawn`, use its `…Async` form and `await` it, or take it out of the `async` body |
| `E0769`         | A task borrowing a value its launching function keeps and owns — once whose handle leaves that function (returned, stored outside it, passed to a function that keeps it), or whose handle dies with it unread on some path out (an early `return`, a `throw` outside a `try`, the end of the body). A direct call to an `async fn` counts as a launch. Declare the target's parameter `own`, or `await` the handle on every path out |
| `E0770`         | A `synchronized` operand that is not a reference to an object — a primitive, a `string`, an array slot, or a stdlib lock object (`ReentrantLock`, `ReadWriteLock`, `Semaphore`), whose class is a handle rather than a reference. The monitor is keyed on the operand's address, so such a block would exclude nothing. Guard the object itself, or take a lock through its own `lock()` |
| `E0772`         | `===` / `!==` on a value (a number, `bool`, `char`, `string`, enum, struct, tuple or `T[N]`). `===` is reference identity — the same object, array, `Shared<T>`, `Weak<T>` or trait object — and a value has none: use `==` / `!=` |
| `E0773`         | A fixed-size field's `T[N](…)` initialiser whose fill is not a constant. The field holds its N elements itself, so the fill would be evaluated N times where the source evaluates it once. Fill the elements with an index loop instead |
| `E0774`         | A constructor call the compiler cannot pick between: an argument it would widen reaches several candidates (`new C(n)` with `n : i32` against an `(i32)` and an `(i64)`). Refused rather than run by declaration order, which would call a constructor the source never named |
| `E0775`         | A `print` / `println` of a type with no rendering: a `struct`, an `enum`, a tuple, a fixed-size `T[N]`, a `Future<T>`, a range or a function. The error names the argument. A class instance prints as its address |
| `E0776`         | A struct pattern with fields against a value-type `struct`: the pattern reads each field through the scrutinee's address and a `struct` value has none. A `class` / `exception` scrutinee is unaffected, and so is an empty pattern (`Vec2 {}`), which reads nothing |
| `E0777`         | A derived constructor that never reaches a `super(...)`, where the nearest ancestor declaring constructors has no zero-argument one to name. The object is allocated zeroed and the inherited fields are written by the base's constructor, so such a path leaves them at `0` / `null` silently |
| `E0778`         | A second top-level binding of one C symbol no runtime catalogue declares — `@link(symbol = "strlen")` on two `extern "C" fn` declarations. A second binding whose signature marshals differently is left under a suffixed name the link cannot resolve, and pass 1 cannot tell which pairs do, so every second binding is refused. One binding per symbol per program; a catalogued symbol is the runtime catalogue's business (`E0764`) |
| `E0779`         | Retired: an impl block written inside a trait. A block is written at module level, `impl Trait for Type` |
| `E0780`         | An impl block giving a generic trait. The contract names its type parameters and a generic bound does not bind its arguments yet |
| `E0781`         | An impl-block method naming a method the trait does not declare |
| `E0782`         | A required trait method with neither a method in the block nor a default body |
| `E0783`         | One type given one trait by two impl blocks |
| `E0784`         | An impl-block target that cannot carry one: a type this crate declares (it names its traits in its header), a class, a trait, a nullable, a type parameter, or an array of one |
| `E0785`         | A bare `value.method()` that two traits both give the value's type. Name the trait: `Shape::v(value)` |
| `E0786`         | One method written twice in one impl block |
| `E0787`         | `new unzeroed T[n]` outside an `unsafe { … }` block — the slots are left unwritten, so the block is where that is signed for |
| `E0788`         | A method taking `own self` returns a field of the object while its class runs a `drop()` — the move would skip that `drop()` |
| `E0789`         | `share` of a `struct` or an `enum` value — a value has a single owner and cannot be shared |
| `E0790`         | A float as the key of a `HashMap` / `HashSet` — `NaN != NaN`, so a stored key could never be found again. Key by an integer or a `string` |
| `E0791`         | A `HashMap` / `ArrayList` / `HashSet` holding a `T \| null` over a `struct` or `enum` — a stored null and an absent entry would be one answer |
| `E0792`         | A function with a `mut` struct parameter used as a function value — the parameter is the caller's own struct, and a call through a value passes every argument by value |
| `E0793`         | A `mut` struct parameter of a constructor, an `async fn`, an `extern "C"` function or a lambda, or a `spawn` of a function that declares one — such a function works on a copy of its arguments, so the write would never reach the caller |
| `E0794`         | A struct that holds an array, an object or a `Shared<T>` assigned, stored, returned out of a field or passed to an `own` parameter without `copy` or `own` — the line must say whether the value is duplicated or handed over |
| `E0795`         | `copy`, `own` or `mut` where it means nothing: on a value with nothing to copy, hand over or write, `own` on a struct's field or an element, in front of a temporary or outside a call, or written for a parameter that does not claim it |
| `E0796`         | `copy` of a struct holding a field that has no duplicate (an object whose class declares no `clone()`, a function value, a `Weak<T>`). Declare `clone()` on the class, hand the value over with `own`, or hold the field as a `Shared<T>` |
| `E0797`         | `mut` on a parameter of a number, a `bool`, a `char`, a `string` or an enum — nothing a callee does reaches the caller through one. Remove `mut`, and copy the value into a `var` to change it |
| `E0798`         | A variable, parameter, field or element given to a `mut` or `own` parameter without `mut` / `own` in front of it. Write the word the message names: `reset(mut p)`, `keep(own c)` |
| `E0799`         | A `var` read out of a place without `copy`, then changed in part: the change reaches the copy only. Write `var it = copy items[i];`, or change the place itself: `items[i].tag = 7;` |
| `E0800`         | An impl block giving a trait this crate does not declare. A block gives a trait of this crate to a type declared elsewhere (the orphan rule) |
| `E0801`         | A method that names a trait (`fn Score::v`) the type does not implement, or that does not declare the method. Add the trait after `:` in the header, or drop `Score::` |
| `E0802`         | One plain method answering two traits that both declare it. Give each trait its own body: `fn Shape::v(…)`, `fn Score::v(…)` |
| `E0803`         | A trait redeclaring a method of a trait it extends with another signature. Copy the inherited signature, or drop the redeclaration |
| `E0804`         | A collection method that compares, hashes or orders its elements, called on a collection of structs (`ArrayList<P>.indexOf`, `HashSet<P>.add`, `ArrayList<P>.sort`). Hold a class, or key the collection by one of the fields |
| `E0805`         | A bounded integer type whose window holds no value (`i32<5..5>`, `i32<9..3>`). Write a window with at least one value |
| `E0806`         | A bound of a bounded integer that cannot serve: outside the values of its base type (`u8<0..300>`), or not an integer constant |
| `E0807`         | A window written on a type that is not an integer (`f64<0..1>`) |
| `E0808`         | A constant stored into a bounded slot that lies outside its window (`let x : i32<0..28> = 28;`) |
| `E0809`         | A bounded integer written where no store checks it (a type argument, an array element, a pointee, a function type's parameter, a nullable's payload), or `++` / `--` on a bounded slot, or a compound assignment to one whose target is not a plain path. Write `x = x + 1` |
| `E0810`         | An integer intent method (`wrappingAdd`, `saturatingMul`, `checkedSub`, …) given an operand that is not the receiver's own integer type. An intent states what an overflow means for one width, so it never widens an operand: convert the operand first |
| `E0811`         | An integer intent method called with the wrong number of arguments: `wrappingNeg` takes none, the others take one |
| `E0815`         | `T.from`, `T.clamp` or `T.exact` given an argument that is not a number (a `string`, a `bool`, a `char`, a nullable) |
| `E0816`         | A member a primitive type does not have (`i32.WIDTH`, `f64.MAX`), or a primitive type written as a value |
| `E0817`         | `T.from`, `T.clamp` or `T.exact` called with other than one argument |
| `E0818`         | A conversion written on a type that is not an integer (`f64.clamp(n)`), or `from` on anything but an integer or `char` |
| `E0819`         | `T.exact` given a float: a fraction is no integer, so the question is `T.from`'s |
| `E0820`         | A value stored into a bounded integer (`i32<0..28>`) that no guard proves inside its window. A bounded type is a contract the compiler proves, never a check it runs: guard the value (`if (x >= 0 && x < 28) { … }`, or an early `return` on the opposite test) or bring it inside first (`x.min(27).max(0)`) |
| `E0821`         | `as` written into a bounded integer type (`x as i32<0..28>`). A cast would skip the proof every store owes the window: cast to the base integer and guard the value before storing it |
| `E0822`         | A bounded integer on an `extern` declaration or an `extern "C"` function. A caller outside Axle is not held to the window: write the base integer on the signature and prove the window inside Axle |
| `W01xx`         | *(reserved)* warning channel — the compiler emits no warnings                      |

The authoritative list is the `ErrorCode` enum in
`crates/2-sema/axle_sema_core/src/error/code.rs`: every code the
compiler can emit is one of its variants, and the reserved slots
are documented there beside the variants they hold.

## Diagnostics you'll commonly meet

A handful of errors come up often as you learn the language. Each
one below is small, with the shape that triggers it and the fix.

### E0010 — used before it's initialised

A local read before it has been assigned on **every** path that
reaches the read:

```axle
fn pick(flag : bool) : i32 {
    var x : i32;    // declared, not yet assigned
    if (flag) {
        x = 7;          // only the `flag == true` path assigns it
    }
    return x;           // ✗ E0010 — the fall-through path never set `x`
}
```

**Fix:** assign on every path — give `x` an initialiser at the
`let`, or add an `else` (or a default) so each branch sets it
before the read. An exhaustive `match` whose every arm assigns the
local counts as assigning it. After a loop, the local is assigned
when every way out assigned it: the failing test, when the loop has
one, and each `break`. A `continue` is a way into a `for` update, so
the update reads only what every `continue` and the body's end both
assigned.

### E0003 — a name already used

A declaration reuses a name already taken in the same scope — this
includes a global that clashes with a function, or two globals of
the same name:

```axle
let total : i32 = 0;
let total : i32 = 1;   // ✗ E0003 — `total` is already declared
```

A top-level or nested `fn` under a name the compiler resolves ahead of
every user function is refused with the same code — the prelude's names,
the intrinsics `getUnchecked` / `setUnchecked` and the word accesses
(`getU32BE`, …), and the SIMD constructors
(`f32x8`, …) — because a call would never reach it:

```axle
fn getUnchecked(x : i32) : i32 { return x; }   // ✗ E0003 — reserved name
```

**Fix:** rename one of them. Each top-level name (global, function,
type) must be unique across the file's namespaces.

### E0001 — a `class` may not extend `Exception`

A throwable type is declared with the `exception` keyword, not by
subclassing `Exception` from a plain `class`:

```axle
class MyError extends Exception { }   // ✗ E0001
```

**Fix:** declare it as an exception type instead — it implicitly
derives `Exception` and inherits `message`:

```axle
exception MyError {
    constructor(message : string) {
        super(message);
    }
}
```

### E0032 — an inheritance cycle

A class's base chain loops back to itself:

```axle
class A extends B { }
class B extends A { }   // ✗ E0032 — A → B → A is a cycle
```

**Fix:** break the loop — a class hierarchy must be a tree. One of
the two classes should extend a real base (or nothing).

### E0027 — `.` used for a static member

Static members — a `static fn`, an enum variant, a module name —
are reached with `::`, not `.`. The members of a primitive type and of a SIMD
vector type (`i32.MAX`, `i8.from(x)`, `f32x8.splat(0.5)`) are the exception and
are written with `.`:

```axle
class Temp { static fn boiling() : f64 { return 100.0; } }

fn main() : i32 {
    let b : f64 = Temp.boiling();   // ✗ E0027
    return 0;
}
```

**Fix:** use `::` for the static access:

```axle
class Temp { pub static fn boiling() : f64 { return 100.0; } }

fn main() : i32 {
    let b : f64 = Temp::boiling();  // ✓
    return 0;
}
```

The `.` operator is reserved for **instance** members
(`account.deposit(5)`). The `pub` rides along because a static is a
member like any other: unmarked, it belongs to `Temp` alone and
`Temp::boiling()` would earn `E0004` instead.

### E0518 — a `for … of` range must be over integers

The `for … of` loop steps its induction variable by 1 in an
integer register, so the range bounds must be integers:

```axle
fn main() : i32 {
    for (x of 0.0..2.0) { }   // ✗ E0518 — floating-point range
    return 0;
}
```

**Fix:** iterate an integer range and convert inside the body:

```axle
fn main() : i32 {
    for (i of 0..2) {
        let f : f64 = i;              // i32 → f64 is implicit
        println(f.toString());
    }
    return 0;
}
```

### E0031 — `share new` of a stdlib handle class

Stdlib handle classes (locks, channels, atomics, …) are integer
handles onto state the stdlib's native half owns, not heap structs, so they can't be wrapped in a
refcounted `Shared<…>`:

```axle
use std::concurrent::AtomicI32;

fn main() : i32 {
    let a = share new AtomicI32(0);   // ✗ E0031
    return 0;
}
```

**Fix:** allocate it plainly and share it by passing the handle
directly — a handle method is safe to call from a task:

```axle
use std::concurrent::AtomicI32;

fn worker(a : AtomicI32) : void {
    a.addAndGet(1);
}

fn main() : i32 {
    let a = new AtomicI32(0);
    let t = spawn worker(a);           // pass the handle to the task
    await t;
    println(a.get().toString());
    return 0;
}
```

(`Shared<UserClass>` of your own class is fine — the restriction is
specific to stdlib handle classes.)

### E0729 — you can only `spawn` / `await` / `t.timeout(ms)` a portable result

`spawn`, `await` and `t.timeout(ms)` carry a result across a task or coroutine
boundary, so the result type must fit the uniform handle transport.

Integers,
floats, strings, every pointer (heap, borrow, arena, raw), class values, stdlib
handles, tuples and arrays all round-trip. A SIMD vector, a function value, a
`Range`, a nullable, or a nested `Future<T>` does not.

An ordinary
`Thread::run` / `Thread::create` entry is not checked: `.join()` hands no value
back, so the entry's result never crosses the handle. An `async fn` entry is
checked: the thread drives the coroutine, whose result does cross its own
handle on the way.

```axle
fn computeVector() : f32x4 {
    let one : f32 = 1.0;
    return f32x4.splat(one);
}

fn main() : i32 {
    let t = spawn computeVector();   // ✗ E0729 — a SIMD vector can't ride the handle
    return 0;
}
```

**Fix:** box the value behind a heap pointer (or a small class) and
spawn / await that.

The same code refuses a `Future<T>` handed to `spawn` or `Thread::run` — as
an argument, or inside an object passed to it, such as a field of a
`Shared<T>`. A handle is a key into the table of the task that minted it, and
the spawned task may run on another carrier. Await it where it was launched
and pass the value instead.

### E0767 — an `async fn` that reaches a wait which parks its frame

An `async fn` body is a state machine running on the stack of whoever resumes
it. A call that parks — a lock, a channel, a latch, a `Thread.join`, a blocking
socket call or name lookup, the prelude `sleep(ms)`, `Process.waitFor`, or any
function that reaches one of them at any distance — would park that stack with
the machine on it:

```axle
async fn tick() : i32 {
    sleep(10);                       // ✗ E0767 — `sleep` parks the frame
    await Async::sleep(10);
    return 0;
}
```

**Fix:** use the `…Async` form and `await` it (`await Async::sleep(10)`),
reach the call through `spawn`, which gives it a task and a stack of its own,
or move it out of the `async` body. A plain function — `main` included — may
make any of these calls.

The same code refuses **every call through a function value** in an `async
fn` body — a lambda or a named function held in a variable, whether it
captures anything or not. The value names no body, so whether the call parks
cannot be checked. Call the function by name, or `spawn` a plain function that
makes the call through the value.

**A destructor is a call too.** The cleanup the compiler inserts where a value
goes out of scope runs the class's `drop()` on the machine's stack. A `drop()`
that parks — it takes a lock, waits on a channel — is refused at the scope exit
of the `async fn` that would run it, the same way a direct call is:

```axle
use std::concurrent::ReentrantLock;

class Guard {
    l : ReentrantLock;
    constructor(l : ReentrantLock) { self.l = l; }
    drop() { self.l.lock(); }                 // parks
}

async fn f(l : ReentrantLock) : i32 {
    let g : Guard = new Guard(l);            // ✗ E0767 — `g`'s `drop()` parks at the end of `f`
    await Async::sleep(1);
    return 0;
}
```

**Fix:** make `drop()` non-parking, or build and drop the value in a plain
function reached through `spawn`.

### E0769 — a task that outlives a value it borrows

A task borrows an argument the launching function keeps — the function names it
again, or the task may hand back part of it. The function owns that value, and
the task may still be reading it after the function returns.

If the task's
handle leaves the function — returned, stored in a field or in an array the
caller holds, put in a struct, or passed to a function that keeps it — whoever
awaits it does so after the owner is gone, while the task may still be reading
the value:

```axle
class Holder {
    pub n : i32[];
    constructor(n : i32[]) { self.n = n; }
}

fn child(h : Holder) : i32[] { return h.n; }

fn start() : Future<i32[]> {
    let h : Holder = new Holder(new i32[1]);
    return spawn child(h);            // ✗ E0769 — `h` outlives `start` in the task
}
```

**Fix:** hand the value to the task — declare the target's parameter `own` — or
`await` the handle before the function returns.

**A handle that never leaves is the same defect.**

Nothing joins a task whose handle is read on no path out of the function: the
handle dies with the frame, and the frame releases the borrowed value on its way
out while the task may still be reading it.

An early `return`, a `throw` outside
every `try` and the end of the body each end the frame, so the handle must be
read on all of them. One `await` per path is enough, and a branch that returns
early needs its own:

```axle
class Holder {
    pub n : i32[];
    constructor(n : i32[]) { self.n = n; }
}

fn child(h : Holder) : i32[] { return h.n; }

fn early(skip : bool) : i32 {
    let h : Holder = new Holder(new i32[1]);
    let f : Future<i32[]> = spawn child(h);
    if (skip) { return 0; }           // ✗ E0769 — this path abandons `f`, and `h` with it
    let a : i32[] = await f;
    return a[0];
}
```

Any reading settles the handle — an `await`, a hand-over to a callee, a copy, a
store, a `return` — because each leaves it with someone who can join the task.
What is refused is a handle nothing touches again. A handle held only in a
field, and a task that borrows nothing, are not refused: the first cannot be
traced, and the second owns what it holds.

**A direct call to an `async fn` is a launch too.** It carries no handover stamp,
but the coroutine frame the call builds keeps a pointer to an argument the
caller still owns for as long as the handle lives. Returning that handle is the
same defect as returning a `spawn`'s, and the same `Fix` applies.

### E0770 — a `synchronized` operand that is not a reference

A `synchronized` block's monitor is keyed on the **address** its operand
evaluates to, so the operand has to be something with an address: an object.
A primitive, a `string` or an array slot has none, and the block would take a
monitor nothing else can reach — exclusion that looks real and is not:

```axle
fn bump(n : i32) : i32 {
    synchronized (n) {              // ✗ E0770 — `n` names no address
        n = n + 1;
    }
    return n;
}
```

The same mistake is easy to make with a lock object, and is worth knowing
about because it *looks* right. `ReentrantLock`, `ReadWriteLock` and
`Semaphore` are handle classes: their value is a handle, not a reference, so
`synchronized (myLock)` would key on the handle rather than on the lock that
`myLock.lock()` takes. Two such blocks in two functions would be two different
monitors, and neither would be the lock:

```axle
use std::concurrent::ReentrantLock;

fn main() : i32 {
    let m : ReentrantLock = new ReentrantLock();
    synchronized (m) {              // ✗ E0770 — take `m.lock()` instead
        println("held");
    }
    return 0;
}
```

**Fix:** guard the object the section protects — `synchronized (self.counter)`
— or, for a lock object, take it through its own `lock()` / `unlock()`.

**And a monitor nothing can reach costs nothing.** When the guarded object
cannot leave the frame that allocated it — a plain local, never re-pointed,
whose address never escapes — the compiler proves no thread, task or coroutine
can name it and emits **no lock at all**. Guarding anything shared keeps the
real lock.

### E0780–E0786, E0800 — impl-block diagnostics

An `impl Trait for Type { … }` block is validated at its declaration. One wrong
method or target drops the whole block, and every slot it reserved is written
with an error body.

| Code | Trigger |
|---|---|
| `E0800` | the trait is not declared in this crate (the orphan rule) |
| `E0780` | the trait declares type parameters |
| `E0781` | a method names one the trait does not declare |
| `E0782` | a required method has neither a method in the block nor a default |
| `E0783` | the type is given the trait by two blocks |
| `E0784` | the target is declared in this crate, or is a class, a trait, a nullable, a type parameter or an array of one |
| `E0786` | one method is written twice in one block |

```axle
trait Two {
    fn a(self) : i32;
    fn b(self) : i32;
}

impl Two for i32 {          // ✗ E0782 — `b` is never written
    fn a(self) : i32 { return 1; }
}
```

**Fix:** write every required method, or give it a default in the trait; for
E0784, name the trait in the type's own header (`struct Rect : Two`).

### E0801, E0802 — a method that names its trait

In a class, struct or enum, `fn Shape::v(self)` gives the method `v` of the
trait `Shape` its own body.

| Code | Trigger |
|---|---|
| `E0801` | the type implements no trait `Shape`, or `Shape` declares no `v` |
| `E0802` | two traits the type implements both declare `v`, and one plain `fn v` answers both |

```axle
trait Shape { fn v(self) : i32; }
trait Score { fn v(self) : i32; }

class Board : Shape, Score {   // E0802
    constructor() { }
    fn v(self) : i32 { return 1; }
}
```

Write `fn Shape::v(self)` and `fn Score::v(self)`, then call
`Shape::v(board)` or `Score::v(board)`.

### E0803 — a redeclaration that changes the inherited signature

A trait may declare again a method of a trait it extends, to document it in
its own terms. It stays the same contract, so its signature does not change.

```axle
trait Flush { fn flush(self) : i32; }
trait Sink : Flush {
    fn flush(self) : i64;   // E0803: Flush declares flush(self) : i32
}
```

Copy the inherited signature, or drop the redeclaration.

### E0011 — an unrecognised declaration annotation

An `@<name>` on a function, a class, a method, or a field that is not one of
the compiler's fixed set of annotations:

```axle
@floatt(fast)
fn dot(a : f64, b : f64) : f64 {
    return a * b;
}
```

```
✗ E0011 — `@floatt` is not a recognised annotation
  Help: did you mean `@float`? The recognised annotations are @target,
        @link, @float, @heat, @inline, @layout, @upsert, @derive.
```

A value written as an annotation of its own is refused the same way, and the
suggestion is the annotation that takes it — `@fast` answers
``did you mean `@float(fast)`?``, `@cold` answers ``did you mean `@heat(cold)`?``.

The same code covers a value an axis annotation does not have:

```
✗ E0011 — `strcit` is not a value of `@float`
  Help: did you mean `@float(strict)`? It takes one of `@float(fast)`,
        `@float(strict)`, `@float(contract)`.
```

**Fix:** spell it as one of the recognised names or values, or remove it — an
annotation outside this list is rejected rather than compiled away with
its intent silently unapplied.

### E0012 — an annotation where it does not apply

A recognised annotation on a declaration it does not concern — `@layout` on a
function, `@float` on a class, `@link` on a method, `@target` on a field:

```axle
@layout(packed)
fn size() : i32 {
    return 4;
}
```

```
✗ E0012 — `@layout` does not apply to a function
  Help: `@layout` applies to a class, a struct; move it there, or remove it.
```

Nothing would read the annotation there, so the program would compile as if it
were absent. The [annotations reference](../vectorisation/annotations.md) lists
where each one applies.

An `extern "C" from "…"` block is a site of its own, and it admits `@target`
alone: any other annotation written before the block is refused with
**E0012**. `@link(symbol = …)` names one declaration, so it is never bound to
every member at once; write it on the member it describes:

```axle
@target(os = windows)
extern "C" from "winmm" {
    @link(symbol = "timeBeginPeriod")
    fn beginPeriod(ms : i32) : i32;
}
```

**Fix:** move it onto the kind of declaration it names, or remove it.

### E0787 — `new unzeroed` outside an `unsafe` block

`new unzeroed T[n]` leaves its slots exactly as the allocator returned them, so reading one you never
wrote is reading leftover bytes. The form is a promise that every slot is written before it is read,
and the compiler wants it signed for:

```axle
fn main() : i32 {
    let a : i32[] = new unzeroed i32[4];   // ✗ E0787
    a[0] = 1;
    return a[0] - 1;
}
```

```
✗ E0787 — `new unzeroed` leaves its slots unwritten and is only allowed inside an `unsafe { … }` block
  Help: write `new T[n]` for slots that start zeroed, or wrap the allocation in `unsafe { … }` once every slot is written before it is read.
```

**Fix:** drop the modifier (plain `new T[n]` starts zeroed), or put the allocation in an `unsafe` block.
A buffer of owning elements (`string`, objects with a destructor) is zeroed anyway, because releasing it
visits every slot. See [Memory model — skipping the clearing](../memory/memory.md).

### E0788 — a field moved out of an `own self` receiver whose class has a `drop()`

A method taking `own self` consumes the object. Returning one of its fields takes that storage out of the
object, so the object is not torn down at the end of the method (the buffer would be freed twice
otherwise). When the class declares a `drop()` — or inherits one — that teardown is the place the
`drop()` runs, so the move would silently skip it: a `drop()` that closes a file or a socket would leak it.

```axle
class Handle {
    pub(file) buf : i32[];
    constructor() { self.buf = new i32[2]; }
    drop() { println("closing"); }
    pub fn take(own self) : i32[] {
        return self.buf;   // ✗ E0788
    }
}
```

```
✗ E0788 — `self.buf` is moved out of `self`, and its class's `drop()` would never run
  Help: Returning a field from a method taking `own self` hands that storage on without tearing the object down, so the user-written `drop()` is skipped. Return a value created for the caller instead of the field, give this owner a value of its own, or hold the field as a `Shared<T>`.
```

**Fix:** return a value built for the caller, or hold the field as a `Shared<T>`. A class without a
`drop()` may return a field of a consumed receiver, and an `own self` method that moves nothing out still
runs the `drop()`.

### E0789 — `share` over a `struct` or an `enum`

`share` hands one *object* to several owners. A `struct` or an `enum` bound by value is copied at every
assignment, so there is no object to count references to. A struct allocated with `new` is an object and
shares like a class.

```axle
struct Point { x : i32; y : i32; }

fn main() : i32 {
    let p : Point = Point { x: 1, y: 2 };
    let s = share p;   // ✗ E0789
    return 0;
}
```

```
✗ E0789 — `Point` is a struct or an enum value, which has a single owner and cannot be shared
  Help: Declare it as a `class` to share it: `share` and `Shared<T>` hand one object to several owners, and a `struct` or `enum` value is copied at every assignment instead.
```

**Fix:** declare the type as a `class`. Sharing a scalar, a `string`, a class or a freshly allocated array is
unchanged.

### E0794 — a struct that holds an array, copied without saying so

A struct that holds an array, an object or a `Shared<T>` is never copied in silence: two values would name one
array, and a write through either would show through the other. The line has to say which it means.

```axle
struct Buf { pub data : i32[]; pub len : i32; }

fn main() : i32 {
    let a = Buf { data: [1, 2], len: 2 };
    let b = a;      // ✗ E0794
    return b.len;
}
```

```
✗ E0794 — `Buf` holds an array, an object or a `Shared<T>`, so this line must say what happens to it
  Help: Write `copy <value>` to duplicate it and keep the original readable, or `own <value>` to hand it over and stop using the original.
```

**Fix:** `let b = copy a;` for a second, independent value, or `let b = own a;` to move it. The same error is
raised by a store (`h.buf = a;`), a returned field, a member of a literal and an argument to an `own` parameter.
A struct of plain data is not concerned: `let b = a;` copies it.

### E0795 — `copy` or `own` where it has nothing to say

The two words are for a struct that changes hands. They are refused where nothing does.

```axle
struct Buf { pub data : i32[]; pub len : i32; }

fn total(b : Buf) : i32 { return b.len; }

fn main() : i32 {
    let a = Buf { data: [1, 2], len: 2 };
    return total(copy a);      // ✗ E0795
}
```

```
✗ E0795 — `copy` is written for the parameter `b`, which only reads its argument
  Help: Remove `copy`: the function does not keep the value. Declare the parameter `own` if it should, or write `drop` on the variable after the call to end the value's life.
```

**Fix:** pass `a` as it is. The same code is raised by `mut` or `own` written for a parameter that claims the
other right (or none), by a marker in front of a temporary or outside a call, by `copy` on a value that is not a
struct, and by `own` on a struct's field or an array element — only a variable can be dead afterwards:

```
✗ E0795 — `own` takes a variable or an `own` parameter, not a field or an element
  Help: A field handed on would stay inside a value that still releases it. Write `copy` to duplicate it, or hand over the whole value.
```

### E0796 — a `copy` of a struct with a field that has no copy

`copy` duplicates a struct field by field. A field with no duplicate stops it.

```axle
class Cell {
    pub v : i32;
    constructor(v : i32) { self.v = v; }
}

struct Holder { pub cell : Cell; pub n : i32; }

fn main() : i32 {
    let h = Holder { cell: new Cell(11), n: 1 };
    let g = copy h;      // ✗ E0796
    return g.n - h.n;
}
```

```
✗ E0796 — this struct cannot be copied: its field `cell` is a `Cell*`, which has no duplicate
  Help: A class says how its objects are duplicated by declaring `clone()`. Otherwise build the new value field by field, hand the original over with `own`, or hold the field as a `Shared<T>` so both values can name it.
```

**Fix:** give the class a `pub fn clone(self) : Cell` (or `@derive(Clone)`), and `copy` calls it. A function
value, a `Weak<T>` and a nullable struct have no copy; hand such a struct over with `own`. See [Structs: `copy` and `own`](../memory/structs-copy-and-own.md).

### E0797 — `mut` on a number, a string or an enum

`mut` says the callee writes what the caller passed: its struct, its object,
its array. A number, a `bool`, a `char` or a `string` is handed over as a
value, so nothing the callee does reaches the caller.

```axle
fn grow(mut n : i32) : void {   // ✗ E0797
    n = n + 1;
}
```

```
✗ E0797 — the parameter `n` is declared `mut`, and a `i32` has nothing a callee can write through
  Help: `mut` says the callee writes the caller's struct, object or array. Remove it: the callee reads the `i32`, and copies it into a `var` to change it.
```

**Fix:** remove `mut`. To work on a changing copy, write `var left = n;` at the
top of the body — a parameter itself is never reassigned (E0004). To hand a
new value back, return it.

### E0798 — a call that does not grant what its parameter claims

A parameter declared `mut` writes the caller's value, and one declared `own` takes it. The call site says
the same thing in front of the argument, whenever the argument is a variable, a parameter, a field or an
element the caller still holds.

```axle
struct Point { pub x : i32; pub y : i32; }

fn reset(mut p : Point) : void { p.x = 0; }

fn main() : i32 {
    var p = Point { x: 1, y: 2 };
    reset(p);                    // ✗ E0798
    return p.x;
}
```

```
✗ E0798 — `reset` writes its argument `p`: write `mut` before it at the call site
  Help: The parameter `p` is declared `mut`, so the caller grants it the same way: `reset(mut value)`.
```

**Fix:** write the word in front of the argument: `reset(mut p)`, or `keep(own c)` for an `own` parameter of an
object, an array or a `Trait`. A `Shared<T>` takes no marker: the callee takes a reference of its own. A value built in the argument (`keep(new Cell(1))`) takes no
marker. The reverse mistake — `mut` or `own` written for a parameter that does not claim it — is E0795.

### E0799 — a write into a silent copy

A struct read out of an element, a field or a parameter is a copy. Changing part of that copy leaves the place
as it was, which reads like a change to the place.

```axle
struct Item { tag : i32; }

fn main() : i32 {
    let items : Item[] = new Item[1];
    var it = items[0];
    it.tag = 7;                  // ✗ E0799
    return items[0].tag;
}
```

```
✗ E0799 — `it` is a copy of the place it was read from, and this write changes the copy only
  Help: Say which one you mean: `var it = copy …;` for a copy of your own, or write the place itself
  (`items[i].x = …`) to change it.
```

**Fix:** `var it = copy items[0];` keeps a copy you change; `items[0].tag = 7;` changes the element. Replacing
the whole value (`it = Item { tag: 7 };`) is never refused.

### A construct from another language

A word that belongs to another language is refused **where it begins**, once, with the form Axle uses.
Each of these is a single error on exactly the wrong word, and the rest of the function is still read
normally:

| You wrote | The error points at | Write |
|---|---|---|
| `loop { … }` | `loop` | `while (true) { … }` |
| `switch (x) { … }` | `switch` | `match x { … }` |
| `foreach (x in xs) { … }` | `foreach` | `for (x of xs) { … }` |
| `elif (c) { … }`, `elsif`, `elseif` | `elif` | `else if (c) { … }` |
| `unless (c) { … }` | `unless` | `if (!c) { … }` |
| `function f() …`, `def`, `fun`, `func` | the keyword | `fn f() : T { … }` |
| `for x in xs`, `for (x : xs)` | `in` or `:` | `for (x of xs)` |
| `fn f() -> T`, `fn f() T` | the arrow or the type | `fn f() : T` |
| `a and b`, `a or b`, `not a` | the word | `a && b`, `a \|\| b`, `!a` |
| `println!(…)` | the `!` | `println(…)` |
| `new shared C(…)` | `shared` | `share new C(…)` |

The refusal only fires in the shape that cannot be anything else: a function named `switch`, or a variable
called `loop` or `and`, keeps working.

## When the message isn't enough

If a message points at the wrong span, or the hint isn't
actionable, that's a bug — report it on the project tracker
with the source snippet, the exact compiler version
(`axle --version`), and what you expected. The error UX is
considered a feature, not an afterthought.

---

## Limits / Uncabled

| Feature | State | Detail / workaround |
|---|---|---|
| `warning` and `note` severities | Not cabled | The diagnostic type carries no severity field, so every diagnostic is an `error`. Editor lints (hints, warnings) exist only in the language server. |
| Reserved and retired code numbers | Not emitted | Held so an id is never reused for another subject. Search for the code in the ranges table above. |
| `E0292` for a cross-target build | Not checked | The lane cap is read from the machine running the compiler, whatever `--target` says. |
| `E0700`, `E0701`, `E0705` | Not implemented | Async lambdas, `async { }` expressions and nested type declarations are refused with a span. Use a named `async fn`, a plain function, or a top-level type. |
| Wording of a message | Not stable | The code is stable and is what scripts should key on; the sentence may be reworded between releases. |
| One error per root cause | By design | Downstream errors caused by the same mistake are suppressed, so fixing the first can clear several. |

## See also

- [Language tour](../language/tour.md) — the surface syntax most
  diagnostics point at.
- [Memory model](../memory/memory.md) — ownership rules behind the
  E0501–E0506 family.
- [`Shared<T>` reference counting](../memory/shared.md) — the lifecycle
  rules that produce refcount-imbalance diagnostics.
- [SIMD and auto-vectorisation](../vectorisation/simd.md) — the E0714–E0718
  vector-method dispatch errors in context.
- [Error handling](./error-handling.md) — patterns Axle
  programmers actually write.
- [Exception dispatch](./exception-dispatch.md) — how `throw` /
  `catch` resolve underneath the checked-exception model.
- [Concept index](../language/concept-index.md) — every error-code range
  cross-linked to where it's documented.
