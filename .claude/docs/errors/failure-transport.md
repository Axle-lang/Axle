# Failure transport — what carries an exception between two functions

> **STATUS** : the model is being landed, and the page says what is built.
> **Built**: the escaping set is a mask with dense ranks (`ErrorMask` /
> `ErrorRanks`); each call site is classified (`CallSiteFacts::escape`); a
> function's signature can carry the failure (`read::function::fail_shape`); the
> payload travels in the caller-owned **failure record** and the site branches on
> the tag, with no runtime call on that path; and a `try` whose clauses cover
> everything that can reach it has no rethrow tail (`HirTryCatchStmt::rethrow`).
> **Not built**: the tag is still a single bit, so the handler is chosen by the
> class id carried in the record rather than by the tag itself; the C-frame
> abort and the dynamic carriers. Sites whose callee cannot carry the failure
> (a foreign declaration, a constructor, an `await`, a spawn) still probe the
> per-thread slot, and a frame crossing from one transport to the other moves
> the pair between them.
> [`../codegen/lowering/exceptions.md`](../codegen/lowering/exceptions.md) is the
> contract for what ships. Nothing here changes what a program can observe.

## The question

A `throw` inside a callee must become a `catch` in one of its callers, with the
callee's own cleanups, `defer` bodies and `finally` blocks run on the way out.
Two things have to be decided, and only two:

1. **What carries the failure** from the throw to the handler?
2. **How is the handler chosen** among the `catch` clauses the call sits inside?

Where the failure is *stored* is a third question, and today it is answered
"per thread, hidden", which is what makes the other two expensive.

## What the polling transport costs

`throw` writing a hidden per-thread slot and returning normally spreads one
decision — the failure is not in the value — into five unrelated costs:

| | the polling transport |
|---|---|
| **CPU** | a call to a runtime primitive after each site whose callee may raise. It reads memory, so LLVM cannot fold it, cannot see through it, and cannot delete the handler wiring it branches to |
| **RAM** | a per-thread slot alive for the whole process; **one heap allocation per throw** (a thrown exception is an object); a class table registered at startup |
| **threads** | the hidden slot must be swapped at every task switch, or a failure in flight is seen by a sibling task — the only reason that swapping code exists |
| **FFI** | an Axle failure can ride *through* a C frame: the C code resumes after the throw and the cleanups of the frames it crossed are skipped. Silent, therefore wrong |
| **scale** | the escaping sets are recomputed over the whole program, twice per compilation |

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
  return — the slot is a stack slot LLVM folds into a register.
- **The caller branches on a value it already has.** Nothing is read from
  memory, so once the callee is inlined the tag is a constant `0` on every path
  that does not throw, and the failure branch and its handler wiring leave the
  hot path by ordinary constant propagation. That is the point: not a cheaper
  guard, but a guard that stops existing.

### 2. Which functions carry it, and which cannot

The transport is a *signature* decision, so it reaches exactly the functions
whose signature this program decides and whose callers can hand over an
emplacement. Everything else keeps the plain signature, and a caller of one
polls the slot as today:

| the function | why not |
|---|---|
| a **native** symbol the linker resolves | the signature is the C library's |
| an **`extern "C"` export** | something outside the program calls it, with no slot to fill |
| the **entry point** | the C runtime decides its signature; its unhandled path is the abort |
| a **coroutine machine** | the reactor calls it through a function pointer |
| a **constructor** | the allocation path calls it, before the object exists |
| a **destructor** | the runtime invokes it through a function pointer |
| a **first-class value** — a dispatch row, a spawn target, a lifted lambda | reached through the fat-pointer ABI, which has no slot for one |

…and, above all of them, the **linkage gate**: a relocatable bitcode blob (the
stdlib and runtime build) is compiled from its own program, so the
`address_taken` set it sees is not the one a binary linking it computes.
Shaping a signature there would ship a definition whose caller declares
another one — undefined behaviour, not a diagnostic. So a blob never carries
the transport, and the shipped stdlib keeps the plain ABI.

Both sides — the definition and every call site — read one predicate
(`read::function::fail_shape`), for the reason the `fastcc` decision does: a
signature two places disagree about is a crash, not a compile error.

### 3. A handler is chosen by a dense tag, not by a runtime lookup

At the front end a `throw E` / `! E` / `catch e : E` is an **effect and a
name**; the class hierarchy is not the mechanism, it is only the answer to one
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

| shape | carrier |
|---|---|
| a **task** that raises | the task's own record holds the outcome; the consuming verb (`await`, `join`) is where it surfaces — the rule `exception_check` already applies as `ChargeSite::Consumed` |
| a **coroutine** that suspends inside a `try` | its frame, exactly like a local. Nothing is saved at a park and nothing restored at a resume, because there is no per-thread state to keep in step |
| a **C frame** between the throw and the handler | nothing — and that is the rule, see below |

### 5. The boundary rule is where the model gets *safer*, not less capable

C code cannot carry an Axle failure. So a failure **does not cross a C frame**:
a `throw` that would leave an Axle callback by unwinding through the C code
that called it **aborts at the edge**, with a diagnostic naming the callback.

This replaces today's behaviour, where such a failure rides the hidden slot and
the C code resumes: the frames it crossed had their cleanups skipped, which is
unsound, and the program continues after a throw, which is worse. A boundary
that refuses is louder and true.

## What it gives, criterion by criterion

| | result |
|---|---|
| **CPU** | no call tied to exceptions at any site; a `br` on a register, and after inlining the failure path sinks out of the hot path and its wiring is deleted where the effect says no handler can run |
| **RAM** | no per-thread slot, no startup class table for statically-known sets, **no allocation to throw** in the common case. The state is one word in a frame that already exists |
| **safety** | the payload is the caller's from the moment it is written — no dead frame, no skipped cleanup. The FFI rule above removes the one silent continuation the language has |
| **threads** | the failure is local to a frame, so a park, a spawn and a join have nothing to save or restore |
| **FFI** | a call into C returns "nothing failed" because C cannot raise — and a callback that would unwind through C stops at the edge instead of resuming after it |
| **many files in a context** | an escaping set is a **bitmask** (one word covers the usual program) and a **per-function summary**, so per file. The fixpoint runs over summaries and revisits only callers: editing one file no longer re-derives the world. This is also what keeps an editor context cheap |
| **language surface** | none of it changes. `throw`, `! E`, `try` / `catch` / `finally`, the E0005 coverage rule, and the per-site cleanup wiring (`UnwindEdge`, `fault_lower`) stay what they are. The chantier replaces the **transport**, not the semantics |

## What it reuses, deliberately

- **The escaping set** is already computed, and already computed as *what
  escapes* rather than *what the body mentions*
  (`hir_analyses::effects::may_throw`): both halves read the body's own `catch`
  frames — a site whose `catch` covers everything its callee can leave
  propagates nothing, and a `throw` no enclosing clause answers is the only one
  that seeds. The chantier changes its representation (bitmask + summary) and
  stops recomputing it whole-program.
- **The per-site cleanup** is already stamped: `UnwindEdge` / `UnwindReplay`
  name the releases a site must run when a failure leaves it, and `fault_lower`
  already retargets bounded accesses. Those statements become the blocks the
  failure branch enters — the same statements, a different edge.
- **The catch matching** already keys on `TypeId` chains
  (`query::exception_coverage`), so the compile-time resolution has its input.

## Open decisions, and what must be measured first

1. **The convention for a fallible function** — one extra parameter and a tag
   return. Axle owns its calling convention, so this is internal, but it
   changes the shape of every function that can raise, the preloaded stdlib
   bitcode with it (rebuild), and the meaning of an `extern "C"` definition
   (which cannot take the parameter — hence the boundary rule above).
2. **Where the tag is returned when the caller cannot be inlined** — **measured,
   and settled**: `{i64 tag, T}` in registers, the payload in the caller's
   emplacement.

   Measured with `llc -O2` on both targets, at a call site whose callee is only
   *declared* (so the ABI, not an inlining decision, decides):

   | return | x86-64 SysV | Windows x64 |
   |---|---|---|
   | `{i64, i64}` / `{i64, ptr}` (1 mot de valeur) | `RAX:RDX`, aucun accès mémoire | `RAX:RDX` |
   | `{i64, i32}` / `{i64, i8}` (paire non alignée) | `RAX:RDX` | `RAX:RDX` |
   | `{i64, ptr, i64}` (la forme d'une `string`, 3 mots) | `RAX:RDX:RCX` | `RAX:RDX:RCX` |

   Le *fallback* « tag seul en retour + emplacement de valeur fourni par
   l'appelant » a été mesuré au même endroit : il coûte un **store dans le
   callee et un load dans l'appelant à chaque appel** (`leaq 4(%rsp), %rsi`
   avant l'appel, `load` après). La paire gagne sur les deux cibles pour toutes
   les formes testées.

   Ce que la mesure a aussi corrigé : le `subq $40, %rsp` de Windows x64 est le
   **home area obligatoire** de tout appel, présent même pour un retour `i64` —
   ce n'est pas un `sret` caché, et l'agrégat ne passe pas par la mémoire.

   Ce qui reste ouvert : une valeur de retour **plus large que trois mots** (un
   tuple, une grosse structure). Rien ne l'exige encore ; si elle apparaît, la
   forme de repli est le tag dans l'emplacement de l'appelant *pour ces types
   seuls*, et elle se mesurera de la même façon.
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
   the per-site classification (`cannot raise` / `raises, caught here` /
   `raises, escapes`). This is pure logic over the call graph the kernel
   already builds, and it is what the codegen below reads. **Built.**
2. **codegen** — the site's shape: nothing, a test of the tag, or the
   function's own tag return, with the failure record filled by the callee.
   **Built**, except that the dispatch is still a chain of class-id comparisons
   rather than a `switch` on a dense tag. A dense tag would need every `throw` to
   know its class statically, and a rethrown binding does not; the class id the
   record carries answers that case, and LLVM turns the chain into a `switch` on
   its own.
3. **boundary and dynamic carriers** — the C-frame abort, the task record, the
   coroutine frame. **Not started.**

Every step's guard is a sample that **compiles and runs**: a convention
mismatch does not show up in the IR, it shows up as a crash.

## See also

- [`../language/exceptions.md`](../language/exceptions.md) — the surface: `!` sets, `throw`, `catch`, `finally`
- [`../codegen/lowering/exceptions.md`](../codegen/lowering/exceptions.md) — the transport in force, and its two questions
- [`../sema/analyses/effects.md`](../sema/analyses/effects.md) — `may_throw`, the fact this page's model is built on
- [`catalogue.md`](catalogue.md) — the diagnostics that refuse a bad `!` set (E0005, E0001)
- [`.claude/roadmap/features.md`](../../roadmap/features.md) — `§263`, the entry that carries this chantier
