---
title: "Reading compiler errors"
description: "The five rules behind Axle's compiler diagnostics — no jargon, always a hint, always the source — that make error messages easy to scan and fix."
tags: ["errors", "diagnostics", "compiler", "troubleshooting"]
---

# Reading compiler errors

Axle's compiler is built around five rules for error messages.
Knowing them up front makes the messages much easier to scan.

**What this page covers:** the shape of one diagnostic and how to read it ·
severity · the error-code ranges by concern · what to do when a message is
not enough. The worked examples for the codes you meet first are on
[Declaration and trait diagnostics](./declaration-diagnostics.md) and
[Task, ownership and copy diagnostics](./task-and-memory-diagnostics.md).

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
[E0027] Error: Static member `boiling` on `Temp` must be reached with `::`, not `.`
   ╭─[main.axle:2:33]
   │
 2 │ fn main() : i32 { let b : f64 = Temp.boiling(); return 0; }
   │                                 ───────┬──────
   │                                        ╰──────── static member reached with `.`
   │
   │ Help: Write `Temp::boiling(...)`. The `.` operator is for instance members; class / utility statics use the `::` path.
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
| `E0001`–`E0021` | Typing, shape, naming, arity, unreachable code, an unhandled exception (`E0005`, which also refuses a task handle dropped unconsumed when the task declares an exception), literal integer division by zero (`E0019`), an unrecognised declaration annotation (`E0011`), and a known one on a declaration it does not concern (`E0012`) |
| `E0009`, `E0014`–`E0018` | A bare `return;` in a function that returns a value (`E0009`); a type name that is not registered (`E0014`); a method (`E0015`) or a field (`E0016`) the type does not declare; a `Namespace::name` path whose namespace resolves to nothing (`E0017`); a callee that is not a function, method or builtin (`E0018`) |
| `E0026`, `E0029`–`E0030` | Trait conformance: a class that claims a trait but lacks one of its methods (`E0026`), a method whose signature differs from the trait's (`E0029`), a method called through a trait-typed receiver that the trait does not declare (`E0030`) |
| `E0028` | A crate item named through a dependency that exists but is not `pub` |
| `E0033`         | A class named in a `:` list, which lists the traits a type declares. Write the base class with `extends`: `class Sprite extends Node : Renderable` |
| `E0034`         | A plain `new T(...)` (owned, no refcount header) put into a `Shared<T>` slot (binding, store, return, argument, field or payload) |
| `E0036`–`E0038` | A cross-crate item that does not exist in the named dependency (`E0036`), signed and unsigned integers mixed in one operation (`E0037`), unary `-` on an unsigned integer (`E0038`) |
| `E0039`         | `share` / `unshare` on a payload with no class beneath its pointer wrappers — a primitive has no fields to copy behind a refcount header — or an ownership verb given an operand of the wrong tier (`unshare` of an owned object, `share` of a `Shared<T>`) |
| `E0040`–`E0041` | `super(...)` in a class that declares no base class (`E0040`), or where no class up the base chain declares a constructor (`E0041`) — only a constructor written on a class is reachable |
| `E0281`         | Ownership declaration — a `mut` parameter declared but never mutated. (`own` consumed twice is caught by the branch-aware flow lattice, `E0501`; `E0282` is retired — its variant was removed, and no diagnostic emits it.) |
| `E0283`         | A read-only `self` receiver or parameter is mutated — a field or element write, a call to a `mut self` / `own self` method, or the parameter passed to a `mut` parameter, through one declared without `mut`. It holds for every type: a struct, a class, an array, a `Shared<T>` |
| `E0292`         | `@vectorize(width: N)` requests a lane width the compiling machine cannot execute (`N` exceeds the host CPU's maximum lane count, whichever `--target` is given) |
| `E0293`–`E0294` | Bounds analysis (compile-time index out of bounds, negative index)                |
| `E0501`–`E0506` | Ownership flow lattice: `E0501` (a value consumed on one path and read after, or consumed twice, or the variable of a `for … of` over a collection read after a call that modifies that collection — including an enum value whose payload a `match` binder moved out), `E0504` (an `own` argument transferred out of a binding the caller only borrowed), `E0505` (a conditional consume, then a read), `E0506` (a read after `drop`: of a binding, of a field or constant-index slot, or of an alias of one; or a `drop` that covers only some paths, which would leave the other path leaking). `E0503`, `E0507` and `E0508` are reserved. `E0502` flags a field's value handed to a new owner, directly or through a local bound from the field, while the object it was read out of still releases that field at teardown — two owners of one allocation, released twice; it points at the transfer, and a read of the vacated field afterwards is `E0501` |
| `E0509`–`E0510` | Concurrency (a launch handed a borrowed object or the address of a local; a handle consumed twice, by `await`, `.timeout(ms)` or `Future::all` — through a copy, an array element, or a function that awaits its parameter) |
| `E0511`         | A `Closeable` local, or an `own` parameter, that some path ends without a `close()` — a `return`, a `break` / `continue` leaving its block, or the end of its block. Close it with `try (f : T = …) { … }` or `defer f.close();` |
| `E0513`         | A `borrowed` / `mut` reference — or an owning field read out of one, like `m.store` — escapes its owner: returned from the function, or stored into a field, an array element, or through a pointer (only `own` / `Shared<T>` may outlive the call) |
| `E0514`         | `drop p`, `drop p.field` or `drop p[0]` where `p` is a parameter the callee only borrowed — the caller still owns the buffer and releases it too, so the callee's call is a double free |
| `E0517`         | `for … of` iterable that is not a `Range<T>` (written in the header or held in a value), an array, or an iteration protocol |
| `E0521`         | `share x` of a value the function does not own whole: a parameter it only borrows (`n : T`, `mut n : T`, a `self` / `mut self` receiver), a local naming such a parameter's object or held inside another one (`let c = o.child;`), a field or an element. Whatever still holds the object would release it a second time. Declare the parameter `own n : T` (`own self`), or share a fresh object with `share new …`. Also `unshare s` where `s` is a parameter (`own` included), a field or an element: its holder releases that reference too. Unshare the handle in the caller, or copy it into a local first |
| `E0520`, `E0522` | *(not minted)* a double `share` has no code of its own (a double consume is `E0501`); a shared array is refused under `E0766` |
| `E0526`         | *(reserved, not emitted)* dynamic-array alias origin — an origin the cleanup pass cannot resolve is absorbed conservatively; no diagnostic is raised |
| `E0601`–`E0610` | Generics and traits — an unsatisfied bound (`E0601`), a selected `match type` `unsupported` arm (`E0602`), a generic free-function type argument that cannot be inferred (`E0603`), an owned / heap element in a generic collection (`E0604`), a trait with no declarer used as a value type (`E0605`), type arguments on a non-generic function (`E0608`), a throwable implementing a trait (`E0609`), a stdlib handle class implementing a trait (`E0610`). (`E0607` is a reserved slot, never emitted.) |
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
| `E0709`         | A trait-typed field whose trait has a genuine class declarer — the field's ownership qualifier is dropped in lowering, so a class stored in it would leak |
| `E0710`–`E0713` | `spawn` dispatch — ABI mismatch, stdlib handle method, handle constructor, non-supported call shape |
| `E0714`–`E0718` | SIMD vector method dispatch — unknown method (or the static spelling of an instance op), wrong arity, wrong arg type (a shuffle index out of range, a conversion breaking its width rule), literal lane mismatch, wrong-lane-family op (`fma` on integer lanes, an integer-only op on float lanes, `abs` on unsigned lanes) |
| `E0727`         | Retired — a 64-lane `movemask` answers an `i64` |
| `E0719`         | Wrong concurrency verb — `.join()` on a `Future<T>`, which is consumed with `await`, or `await` on a `Thread`, which is consumed with `.join()`. Refused at compile time, in both directions |
| `E0720`         | Top-level `const` / `let` with a missing or non-constant initialiser (the initialiser must be a literal, an operator over constants or the name of another constant; a call or a cycle is refused) |
| `E0721`–`E0726` | Async structural gates inside an `async fn` body — `await` in a loop / in `defer`-`try`-`synchronized`, `async fn main`, arena use, async fn without any suspension point. (`E0724`, once `spawn` of an `async fn`, is retired — that composition is supported.) |
| `E0728`–`E0729` | `await` of a non-`Future` value, or `.timeout(ms)` without its `await`; `spawn` / `await` / `await t.timeout(ms)` of a result type that cannot ride the uniform handle, or a `Future<T>` handed to `spawn` / `Thread::run` |
| `E0730`–`E0734` | Lambdas and closures — uninferable parameter, non-scalar capture, write to a capture, a capturing closure into `spawn` (directly or in a field of a value handed to it) or live across an `await` (`E0734`) |
| `E0738`–`E0739` | `Future::all` — operand is not a `Future<T>[]`; wrong argument count |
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
| `E0801`         | A method that names a trait (`fn Score::v`) the type does not declare, or that does not declare the method. Add the trait after `:` in the header, or drop `Score::` |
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
| `E0815`         | `T::from`, `T::clamp` or `T::exact` given an argument that is not a number (a `string`, a `bool`, a `char`, a nullable) |
| `E0816`         | A member a primitive type does not have (`i32::WIDTH`, `f64::MAX`), or a primitive type written as a value |
| `E0817`         | `T::from`, `T::clamp` or `T::exact` called with other than one argument |
| `E0818`         | A conversion written on a type that is not an integer (`f64::clamp(n)`), or `from` on anything but an integer or `char` |
| `E0819`         | `T::exact` given a float: a fraction is no integer, so the question is `T::from`'s |
| `E0820`         | A value stored into a bounded integer (`i32<0..28>`) that no guard proves inside its window. A bounded type is a contract the compiler proves, never a check it runs: guard the value (`if (x >= 0 && x < 28) { … }`, or an early `return` on the opposite test) or bring it inside first (`x.min(27).max(0)`) |
| `E0821`         | `as` written into a bounded integer type (`x as i32<0..28>`). A cast would skip the proof every store owes the window: cast to the base integer and guard the value before storing it |
| `E0822`         | A bounded integer on an `extern` declaration or an `extern "C"` function. A caller outside Axle is not held to the window: write the base integer on the signature and prove the window inside Axle |
| `W01xx`         | *(reserved)* warning channel — the compiler emits no warnings                      |

The authoritative list is the `ErrorCode` enum in
`crates/2-sema/axle_sema_core/src/error/code.rs`: every code the
compiler can emit is one of its variants, and the reserved slots
are documented there beside the variants they hold.

## Diagnostics you'll commonly meet

A handful of errors come up often as you learn the language. The
examples sit on two pages, grouped by the question they answer.

- [Declaration and trait diagnostics](./declaration-diagnostics.md): a name used twice, an inheritance cycle, an annotation in the wrong place, an `impl` block that does not fit its trait.
- [Task, ownership and copy diagnostics](./task-and-memory-diagnostics.md): `spawn`, `await`, `async fn`, `synchronized`, `share`, `copy` and `mut`.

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
- [Declaration and trait diagnostics](./declaration-diagnostics.md) — the worked examples for declaration and trait errors.
- [Task, ownership and copy diagnostics](./task-and-memory-diagnostics.md) — the worked examples for task and memory errors.
- [Error handling](./error-handling.md) — patterns Axle
  programmers actually write.
- [Exception dispatch](./exception-dispatch.md) — how `throw` /
  `catch` resolve underneath the checked-exception model.
- [Concept index](../language/concept-index.md) — every error-code range
  cross-linked to where it's documented.
