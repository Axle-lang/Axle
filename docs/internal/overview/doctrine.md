# Doctrine — a green check is a claim, not a fact

**What.** The rules this repository follows when it decides that something is proven, each with the bug that taught it.

**Why.** Every one of these bugs was in the tree while a test, a gate or a comment said it was not. A check answers the question it asks, and only that one.

**How.** Read the section that matches what is being written. The short form is in [`CLAUDE.md`](/CLAUDE.md) §7.

| Writing… | Section |
|---|---|
| a test, a watchdog, a sweep | [Writing a test or a gate](#writing-a-test-or-a-gate) |
| a predicate, a proof, a default | [Writing an analysis](#writing-an-analysis) |
| a memo, a side map, a pass that rebuilds nodes | [Keeping a fact alive between passes](#keeping-a-fact-alive-between-passes) |
| a coercion, a refusal, a check on a value that enters | [Writing a rule at a boundary](#writing-a-rule-at-a-boundary) |
| a deletion, or the sentence "it does not exist" | [Removing, or claiming absence](#removing-or-claiming-absence) |

## Writing a test or a gate

**A gate never shown to fail is decoration.** Adding/editing
`tools/watchdogs/check_*.sh` = adding a fixture it **must reject** and one it
must accept under `tools/watchdogs/fixtures/<gate>/`, wired into
`test_watchdogs.sh`. Write a grep gate against the *rustfmt-formatted* shape of
what it forbids (the raw-builder gate passed over 68 violations because rustfmt
split the chain across lines — that rule is now a lint pass).

**A test must fail without the fix.** Break the code, watch it go red.
(`fast_float_reduction`'s control half folded to `__axle_exit(0)` at `-O3`; both
assertions held on an empty body.)

**Hand-built HIR only proves agreement with your model of sema.** Pair it with a
real front-end sample. (`ctor_init` tests built `stmts` while sema parks the
last statement in `body.result`; a skip-memset optimisation was dead program-wide.)

**A claim nobody has to make is a claim nobody checks.** A property proved
only for the samples that opt in is proved for the samples whose author
thought of it. Invert the default: every case is held to the property, and
the exception is the one that has to be written down, with a reason.

## Writing an analysis

**Derive a fact from the property, never the spelling.** Ask "does the callee
have a body? does the ABI take a handle?", not "how does the node read".
(`arg_is_moved` branched on `HirCallTarget::Method` and leaked every http body.)

**Say which way "conservative" runs.** A defaulting rule names the failure it
protects against *and* the one it opens (`retains_arg`'s `None => true`: safe
against double-free, anti-conservative for leaks).

**A declared type is not the object.** A value typed by a trait or a base
class may be any declarer or subclass, with fields the declared type does
not show. An analysis that reasons from the declared type alone misses what
hides behind it. (A `Shared<T>` held by a class launched behind a trait was
counted without atomics, and two threads freed it under each other.)

## Keeping a fact alive between passes

**A cache hit must leave the same trace as a miss.** When a memoised
fact is program-wide and its projection is per scope (an instance cached for
the merged program, its name bound per crate), registering the projection
belongs to the lookup door, not to the code that produced the fact. A
registration done only on a miss is silent until a second scope reads the hit.
(A dependency's `Model<i32>` could not be named nested by its dependents.)

**A map keyed by `HirNodeId` couples you to every pass that rebuilds a node.** A
re-materialised sub-tree hands the consumer an id the map never saw; a missed
lookup reads exactly like a fact never proven; only an IR-text test notices.
Run type-level changes against those guards even when they cannot plausibly
reach codegen.

**The guard that came back is not always the guard that left.** Count matches
+ site matches are two questions: ask *which function emitted the instruction*
before asking why a fact was lost. (Re-typing `malloc<T>(n)` put back three
`umul.with.overflow` — the teardown's, which had never had a ceiling to read.)

## Writing a rule at a boundary

**Two doors for one boundary diverge.** When a value meets a declared type at
several places — a `let`, a store, a `return`, an argument — a rule added to
one door and not the others is a miscompile in waiting. (A struct method's
`self` passed back to its own method reached LLVM as an address where a value
was declared: the slot door read through it, the argument door did not.)

**A verdict nobody has to read is a verdict somebody drops.** A refusal
returned as a value is only as good as the caller's obligation to look at it:
mark it `#[must_use]`, or make the door consume it.

## Removing, or claiming absence

**A justification that names a mechanism dies with it.** Removing a mechanism →
grep for the comments that justified working around it.

**"Not found" by a tool that cannot see the thing is not absence.** A search
index, a grep with the wrong glob, an agent's "does not exist": check the
exact path before removing a citation. (Five valid sample citations were
deleted from a page because the index does not hold `.axle` files.)

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| "Seen red without the fix" | Reviewer judgement; nothing replays a test on the broken code | A mutation run over the tests a change adds |

## See also

- [`test-suite.md`](test-suite.md) — the layers, and how to choose one for a new test.
- [`watchdogs.md`](watchdogs.md) — the gates, and the harness that proves each still looks for something.
- [`kernels.md`](kernels.md) — engines whose refusals are values.
