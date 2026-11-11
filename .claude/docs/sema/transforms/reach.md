# `reach` — the bodies a binary does not analyse

**What.** A pass that decides, once, which functions a run of the program can
reach, stamps the others `Reach::Unreached` and drops their bodies.

**Why.** A program built on libraries carries several times more bodies than it
runs, and every analysis after the checks walks the whole program. Without the
verdict, the cost of a build follows the size of its dependencies and not the
size of the program.

Code: `crates/2-sema/axle_sema/src/hir_passes/reach/`. Stamp:
`HirFunction::reach`, written through `HirFunction::set_reach`.

## Where it runs

```
blocking checks ──▶ async lowering ──▶ reach ──▶ post-check transforms ──▶ analyses ──▶ codegen
   see every body      mints the          │        walk what is reached
                       machines           └─ only when the driver asked: a binary
```

| Decision | Reason |
|---|---|
| After the blocking checks | a function nobody calls is still refused when it is wrong: diagnostics do not depend on reachability |
| After async lowering | the state machines it mints are reached through their creation sites |
| Only for a binary (`UnreachedBodies::Dropped`) | an IR dump, an object, a header, a check and the editor show a function whether or not `main` calls it; the driver decides (`EmitKind::unreached_bodies`) |
| Not a row of a pass table | it is neither `Optimise` (the `-O0` floor needs it as much as `-O3`) nor read by mandatory work; it is a hand step of the pipeline, like async lowering |

## What is reached

Roots are what the outside world can enter: the entry point and every
`extern "C"` export. The closure then follows three kinds of edge.

| Edge | Source | Covers |
|---|---|---|
| A call | the call graph of `axle_hir_facts::call`, every site, trait slots expanded to their rows | calls, the constructor an allocation runs, `super(...)`, the destructor a release statement runs, every arm of a trait call |
| A function named without being called | `references.rs` | a function value, a closure, a coroutine's resume function, an arena finaliser |
| A type that is named | `references.rs` collects the types, `type_edges.rs` says what each brings | destructors and dispatch bodies codegen calls with no call written in the HIR |

A type is named wherever a value has one: the signature, the locals, every
expression. A release the compiler inserts is therefore covered by the type of
what it releases, whichever statement carries it.

| A named… | keeps | and names |
|---|---|---|
| class, struct or enum | its destructors | the types of its fields and payloads, its base, its subclasses |
| trait | every implementer's dispatch row, the impl-block and default bodies, the box shims, the shared dispatcher and destroyer | every implementer |

## Which way it errs

Every rule over-approximates: a body kept for nothing costs compile time and
nothing else. The other direction is **not silent**. An unreached function is
emitted as a declaration (`units::emits_a_body` reads the stamp), so a body
dropped by mistake is an undefined symbol at the link, naming the function —
never a program that behaves differently.

Nothing is dropped at all in two cases:

| Case | Why |
|---|---|
| The program has no entry point | every body may be somebody's entry |
| A reached body holds a call the resolver could not name | its target could be any function |

## What a dropped body changes downstream

`set_reach(Unreached)` empties the body and the locals in the same step, so no
reader can meet a function stamped unreached that still carries code.

- `HirFunction::is_source_body` and `is_rewritable_body` answer `false` for it:
  every pass that selects its bodies through those doors skips it.
- A whole-program fact joins over fewer callers and writers. That is sound for
  the same reason the pass is: the missing ones never run.
- Generic instances share the class invariant derived on the first of them
  (`relational::invariant::class_invariants`). The first is the first one
  **with a constructor body**, so an instance only unreached code builds does
  not stand for the ones the program runs.

## Guards

- `crates/2-sema/axle_sema/src/tests/reach.rs`: a function no path runs is
  stamped and bodiless; a trait call keeps every implementer and an unmentioned
  trait none; a destructor keeps what it calls; a function taken as a value is
  kept; a program without an entry point and an inspection run drop nothing;
  an unreached generic instance does not stand for its siblings.
- `hir_passes::reach::references` unit tests: what a body names.
- The compile-and-run corpus builds binaries, so every sample links against the
  reached set: a body dropped by mistake fails that sample's link.

## Limits

| Limit | Status |
|---|---|
| The passes that run before it — the pre-check transforms and the blocking checks with their interleaved transforms, drop insertion among them — still walk every body | Kept: the checks must judge every function, and they read what those transforms produce |
| No artefact shows the IR of the pruned pipeline: `--emit=llvm` keeps every body, so the IR floors of the benchmarks measure the unpruned program | Open in the ledger |
| The trait rule keeps every implementer of a trait that is named, constructed or not | Accepted: the dispatch `switch` names each of them |

## See also

- [`../pipeline/overview.md`](../pipeline/overview.md) — where the step sits.
- [`../../codegen/binary/codegen-units.md`](../../codegen/binary/codegen-units.md) — the partition that reads which bodies are emitted.
