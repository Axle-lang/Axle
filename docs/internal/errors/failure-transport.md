# Failure transport — what carries an exception between two functions

> **STATUS** : the model is partly built. The page says what is built and what is not.
>
> **Built**:
>
> - the escaping set is a mask with dense ranks (`ErrorMask` / `ErrorRanks`, `crates/0-base/axle_hir_core/src/verdict/effects/error_mask.rs`);
> - a function's signature can carry the failure (`read::function::fail_shape`);
> - the payload travels in the caller-owned **failure record**, and the call site branches on the tag with no runtime call on that path;
> - a `try` whose clauses cover everything that can reach it has no rethrow tail (`HirTryCatchStmt::rethrow`).
>
> **Not built**:
>
> - the tag is still a single bit, so the handler is chosen by the class id carried in the record rather than by the tag itself;
> - the C-frame abort and the dynamic carriers;
> - sites whose callee cannot carry the failure (a foreign declaration, a constructor, an `await`, a spawn) still probe the per-thread slot.
>
> A frame crossing from one transport to the other moves the pair between them.
>
> [`../codegen/lowering/exceptions.md`](../codegen/lowering/exceptions.md) is the
> contract for what ships. Nothing here changes what a program can observe.

**What.** The design of how a failure travels from a `throw` to the `catch` that
handles it, and which parts of that design the compiler already ships.

**Why.** The current transport answers "where is the failure?" with a slot hidden
in each thread, which costs a runtime call at every site that may raise and makes
tasks, coroutines and foreign frames hard to reason about.

**How to read.** Start from the question:

| Question | Section |
|---|---|
| What problem is solved? | [The question](#the-question), [What the polling transport costs](#what-the-polling-transport-costs) |
| What is the design? | [The model](#the-model) |
| Which functions carry the failure? | [2. Which functions carry it](#2-which-functions-carry-it-and-which-cannot) |
| What is left undecided? | [Open decisions](#open-decisions-and-what-must-be-measured-first) |
| What is not built? | [Limits / Uncabled](#limits--uncabled) |

## The question

A `throw` inside a callee must become a `catch` in one of its callers, with the
callee's own cleanups, `defer` bodies and `finally` blocks run on the way out.
Two things have to be decided, and only two:

1. **What carries the failure** from the throw to the handler?
2. **How is the handler chosen** among the `catch` clauses the call sits inside?

Where the failure is *stored* is a third question. The polling transport answers it
"per thread, hidden", which is what makes the other two expensive.

## What the polling transport costs

`throw` writing a hidden per-thread slot and returning normally spreads one
decision — the failure is not in the value — into five unrelated costs:

| Criterion | The polling transport |
|---|---|
| **CPU** | A call to a runtime primitive after each site whose callee may raise. It reads memory, so LLVM cannot fold it, cannot see through it, and cannot delete the handler wiring it branches to. |
| **RAM** | A per-thread slot alive for the whole process; one heap allocation per throw (a thrown exception is an object); a class table registered at startup. |
| **Threads** | The hidden slot must be swapped at every task switch, or a failure in flight is seen by a sibling task. That swapping code is the only reason it exists. |
| **FFI** | An Axle failure can ride *through* a C frame: the C code resumes after the throw, and the cleanups of the frames it crossed are skipped. Silent, therefore wrong. |
| **Scale** | The escaping sets are recomputed over the whole program, twice per compilation. |

## The model

### 1. A failure is a value, and the callee writes it where the caller owns it

A function that may raise takes **one extra parameter — a failure slot owned by
the caller** — and returns a small **tag** (`0` = it returned normally). The
tag is the *state*; the payload goes into the caller's slot.

Two consequences, both structural:

- **The payload never lives in a frame that dies.** It is materialised in the
  caller's storage, so there is no pointer into a returned frame, no ownership
  question at the boundary, and **no allocation on the throwing path** unless
  the program itself boxes the payload. A `throw` becomes as cheap as any other
  return: the slot is a stack slot LLVM folds into a register.
- **The caller branches on a value it already has.** Nothing is read from
  memory, so once the callee is inlined the tag is a constant `0` on every path
  that does not throw, and the failure branch and its handler wiring leave the
  hot path by ordinary constant propagation. That is the point: not a cheaper
  guard, but a guard that stops existing.

The failure path, as the built code draws it:

```text
callee                                   caller (call site)
------                                   ------------------
throw E ──▶ payload into the record ──▶  %pair = call { i64, T } @f(args…, ptr %emplace)
            return tag Left              %tag  = extractvalue %pair, 0
                                         tag == Left ? ──▶ chain of class-id compares
                                                            ──▶ catch arm, or the failure exit
            return tag Answered ──────▶  tag == Answered: field 1 is the result
```

### 2. Which functions carry it, and which cannot

The transport is a *signature* decision, so it reaches exactly the functions
whose signature this program decides and whose callers can hand over an
emplacement. Everything else keeps the plain signature, and a caller of one
polls the per-thread slot:

| The function | Why not |
|---|---|
| a **native** symbol the linker resolves | the signature is the C library's |
| an **`extern "C"` export** | something outside the program calls it, with no slot to fill |
| the **entry point** | the C runtime decides its signature; its unhandled path is the abort |
| a **coroutine machine** | the reactor calls it through a function pointer |
| a **constructor** | the allocation path calls it, before the object exists |
| a **destructor** | the runtime invokes it through a function pointer |
| a **first-class value** — a dispatch row, a spawn target, a lifted lambda | reached through the fat-pointer ABI, which has no slot for one |

Above all of them is the **linkage gate**.

A relocatable bitcode blob (the stdlib and runtime build) is compiled from its own
program. The `address_taken` set it sees is not the one a binary linking it
computes. Shaping a signature there would ship a definition whose caller declares
another one: undefined behaviour, not a diagnostic. So a blob never carries the
transport, and the shipped stdlib keeps the plain ABI.

Every row above except the linkage gate is one sema verdict,
`HirFunction::failure_record`, stamped by `hir_analyses::failure_record` once
`may_throw` and `address_taken` have run.

The linkage gate is a property of the build, not of the program, so codegen asks
it beside the verdict. Both sides (the definition and every call site) read that
one pair (`read::function::fail_shape`). This is the reason the `fastcc` decision
has too: a signature two places disagree about is a crash, not a compile error.

### 3. A handler is chosen by a dense tag, not by a runtime lookup

At the front end a `throw E` / `! E` / `catch e : E` is an **effect and a
name**. The class hierarchy is not the mechanism; it only answers one
question: *does `catch IOException` cover a `FileNotFoundException`?* That
question is settled at compile time, because **the set of exceptions a call can
raise is closed and known at the site**.

So each site's escaping set is mapped to **dense integer tags**, ordered
most-derived first, and a `try` lowers to a `switch` on the tag — the clause
order the source wrote, resolved statically. What follows: no class id searched
at run time, no dispatch table to register at startup, no vtable. Selecting a
handler is a comparison of small integers.

### 4. Every dynamic case carries its failure with its carrier

Three shapes cannot be resolved statically. None of them needs a global:

| Shape | Carrier |
|---|---|
| a **task** that raises | the task's own record holds the outcome; the consuming verb (`await`, `join`) is where it surfaces — the rule `exception_check` already applies as `ChargeSite::Consumed` |
| a **coroutine** that suspends inside a `try` | its frame, exactly like a local. Nothing is saved at a park and nothing restored at a resume, because there is no per-thread state to keep in step |
| a **C frame** between the throw and the handler | nothing — and that is the rule, see below |

### 5. The boundary rule is where the model gets *safer*, not less capable

C code cannot carry an Axle failure. So a failure **does not cross a C frame**:
a `throw` that would leave an Axle callback by unwinding through the C code
that called it **aborts at the edge**, with a diagnostic naming the callback.

This replaces the polling behaviour, where such a failure rides the hidden slot and
the C code resumes. The frames it crossed had their cleanups skipped, which is
unsound, and the program continues after a throw, which is worse. A boundary
that refuses is louder and true.

## What it gives, criterion by criterion

| Criterion | Result |
|---|---|
| **CPU** | No call tied to exceptions at any site. A `br` on a register; after inlining the failure path sinks out of the hot path, and its wiring is deleted where the effect says no handler can run. |
| **RAM** | No per-thread slot, no startup class table for statically-known sets, **no allocation to throw** in the common case. The state is one word in a frame that already exists. |
| **Safety** | The payload is the caller's from the moment it is written: no dead frame, no skipped cleanup. The FFI rule above removes the one silent continuation the language has. |
| **Threads** | The failure is local to a frame, so a park, a spawn and a join have nothing to save or restore. |
| **FFI** | A call into C returns "nothing failed" because C cannot raise. A callback that would unwind through C stops at the edge instead of resuming after it. |
| **Many files in a context** | An escaping set is a **bitmask** (one word covers the usual program) and a **per-function summary**, so per file. The fixpoint runs over summaries and revisits only callers: editing one file does not re-derive the whole program. This also keeps an editor context cheap. |
| **Language surface** | None of it changes. `throw`, `! E`, `try` / `catch` / `finally`, the E0005 coverage rule, and the per-site cleanup wiring (`UnwindEdge`, `fault_lower`) stay what they are. The change replaces the **transport**, not the semantics. |

## What it reuses, deliberately

- **The escaping set** is already computed, and already computed as *what
  escapes* rather than *what the body mentions*
  (`hir_analyses::effects::may_throw`). Both halves read the body's own `catch`
  frames: a site whose `catch` covers everything its callee can leave
  propagates nothing, and a `throw` no enclosing clause answers is the only one
  that seeds. The change alters its representation (bitmask + summary) and
  stops recomputing it whole-program.
- **The per-site cleanup** is already stamped. `UnwindEdge` / `UnwindReplay`
  name the releases a site must run when a failure leaves it, and `fault_lower`
  already retargets bounded accesses. Those statements become the blocks the
  failure branch enters: the same statements, a different edge.
- **The catch matching** already keys on `TypeId` chains
  (`query::exception_coverage`), so the compile-time resolution has its input.

## Open decisions, and what must be measured first

1. **The convention for a fallible function** — one extra parameter and a tag
   return. Axle owns its calling convention, so this is internal. It changes the
   shape of every function that can raise, the preloaded stdlib bitcode with it
   (rebuild), and the meaning of an `extern "C"` definition, which cannot take
   the parameter. That is the reason for the boundary rule above.
2. **Where the tag is returned when the caller cannot be inlined** — **settled**:
   the tag and the payload come back as one aggregate, `{i64 tag, T}`, and the
   payload stays in the caller's emplacement.

   The choice was taken from `llc -O2` output on both targets, at a call site
   whose callee is only *declared*, so the ABI decides and no inlining does:

   | Return shape | x86-64 SysV | Windows x64 |
   |---|---|---|
   | `{i64, i64}` / `{i64, ptr}` | `RAX:RDX`, no memory access | `RAX:RDX` |
   | `{i64, i32}` / `{i64, i8}` (unaligned pair) | `RAX:RDX` | `RAX:RDX` |
   | `{i64, ptr, i64}` (the shape of a `string`) | `RAX:RDX:RCX` | `RAX:RDX:RCX` |

   The fallback, a tag alone with the value slot supplied by the caller, costs a
   store in the callee and a load in the caller on every call. The pair stays in
   registers on both targets for every shape tested. The Windows x64 `sub rsp`
   at the call is the mandatory home area that every call carries, even for an
   `i64` return. It is not a hidden `sret` pointer.

   **Still open:** a return wider than three words (a tuple, a large structure).
   Nothing requires one yet. If one appears, the fallback is the tag in the
   caller's slot *for those types only*, and it is to be measured the same way.
3. **The dynamic tag** — a payload whose class is not known statically (a
   handle's outcome, a trait-dispatched payload) needs a runtime tag alongside
   the dense static ones. Its range, and whether the static tags stay dense
   once it exists, is a decision this page leaves open.
4. **The abort at a C boundary** — whether it is always an abort, or whether a
   declared escape hatch (an explicitly boundary-crossing raise, like an
   existing annotation family) is worth having.

## Order of work

The fact first, the transport second:

1. **sema / kernel** — the escaping set as a compact summary per function, and
   what reaches each `try` from it (`HirTryCatchStmt::rethrow`). This is pure
   logic over the call graph the kernel already builds, and it is what the
   codegen below reads. **Built.**
2. **codegen** — the site's shape: nothing, a test of the tag, or the
   function's own tag return, with the failure record filled by the callee.
   **Built**, except that the dispatch is still a chain of class-id comparisons
   rather than a `switch` on a dense tag. A dense tag would need every `throw` to
   know its class statically, and a rethrown binding does not. The class id the
   record carries answers that case, and LLVM turns the chain into a `switch` on
   its own.
3. **Boundary and dynamic carriers** — the C-frame abort, the task record, the
   coroutine frame. **Not started.**

Every step's guard is a sample that **compiles and runs**: a convention
mismatch does not show up in the IR, it shows up as a crash.

## See also

- [`../language/exceptions.md`](../language/exceptions.md) — the surface: `!` sets, `throw`, `catch`, `finally`
- [`../codegen/lowering/exceptions.md`](../codegen/lowering/exceptions.md) — the transport in force, and its two questions
- [`../sema/analyses/effects.md`](../sema/analyses/effects.md) — `may_throw`, the fact this page's model is built on
- [`catalogue.md`](catalogue.md) — the diagnostics that refuse a bad `!` set (E0005, E0001)

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Handler choice from the tag itself | Not built. The tag is still a single bit, so the handler is chosen from the class id carried in the failure record. | A tag wide enough to carry the handler, in the failure-record layout. |
| Boundary carriers: the C-frame abort, the task record, the coroutine frame | Not built. | The boundary and dynamic carriers, step 3 of the order of work above. |
| Sites that cannot carry the failure (a foreign declaration, a constructor, an `await`, a spawn) | Still probe the per-thread slot (`exception/slot.rs`, `axle_has_exception`). A frame crossing from one transport to the other moves the pair between them. | Carrying the failure in the signature at those sites, once they can. |
| Returns wider than three words | Not required yet. The register-pair decision is measured only up to `{i64, ptr, i64}`. | The fallback described in open decision 2, measured the same way. |
