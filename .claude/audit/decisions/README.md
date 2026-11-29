# `decisions/` — what is settled, and is not reopened

> Last review: 2026-11-29

A record here answers **one** question: *why was this proposal refused, or kept in the other direction?* It exists
because a reader who finds the proposal without the decision redoes the work backwards — the ledger still carried
"adopt `T?`" as an open P0 entry when the question had been settled by keeping `T | null`.

## The register

**Most rows point elsewhere, and that is intended**: a decision large enough to carry its own spec stays with its spec;
a decision already written in `.claude/docs/` stays there. The register does not bring them back — it makes them findable
by someone who does not know they exist, which none of the pages can do for the others.

| Subject | Status | Where the argument lives | Where the work lives |
|---|---|---|---|
| Instantiation: `new X()` against `MyClass::new()` | **settled** — `new` stays | [`axle-syntax-coherence-audit.md`](axle-syntax-coherence-audit.md) §1 | — |
| Nullable: `T \| null` against the `T?` suffix | **settled** — `T \| null` stays | [`axle-syntax-coherence-audit.md`](axle-syntax-coherence-audit.md) §2 | — |
| Concurrency model — one `Future<T>` handle, one `await` verb, `Thread` as a second handle | **built** — the spec that designed this model proposed `Task<T>`, removed `async fn` and `.within` for the delay; the language decided the opposite on these three points, and the code is the authority | [`../../docs/concurrency/README.md`](../../docs/concurrency/README.md) | — |
| Immutable `let` by default, local `const` removed | **built** — shipped in 0.17.0 (CHANGELOG, **Breaking**); the rewriting of the pages that promised the opposite is done too (`docs/src/language/tour.md`, `conventions.md`) | [`CHANGELOG.md`](../../../CHANGELOG.md) 0.17.0 | — |
| Review findings refused or deferred — IEEE floating division, `use x::*` glob, port in the module path, `>>>`, `pub(dir)`… | **settled**, each sent to the page that carries the argument (`.claude/docs/`, `E0019`) | [`roadmap/features.md`](../../roadmap/features.md) §79 for directory visibility | — |
| Surface of the syntax — the residue of the coherence sweep | **open**, 3 `PROP-XXX` proposals (029, 047, 049) | [`roadmap/features.md`](../../roadmap/features.md) §15.5 | §15.5 |
| Language surface — the nine questions `D1`…`D9`, each with its candidate answers and their cost | **to be settled** | [`roadmap/features.md`](../../roadmap/features.md) §70…§79 | ledger §70…§79 |
| The word of ownership: `self` stays explicit (no implicit `self`), there is **no `borrow` word** (borrowing is the default, one more word would be noise), and the `own x` marker at the call site is removed (`own` stays a parameter contract) | **settled** — three proposals of the November surface review (`M-02`, `S-06`, the call marker) are refused | [`surface-refusals-2026-11.md`](surface-refusals-2026-11.md); [`../proposals/memory/ownership-contract.md`](../proposals/memory/ownership-contract.md); [`roadmap/features.md`](../../roadmap/features.md) §484 for the marker still accepted by the parser | §484 |
| Ownership transitions are **prefix verbs**, never methods or calls: `share x`, `share new C()`, `unshare s`, `downgrade s`, `upgrade w`; they are verbs only in front of an operand | **built** — shipped under these names (the review proposed `.intoOwned()`, `Shared::new`, `Shared::from`) | [`CHANGELOG.md`](../../../CHANGELOG.md) 0.20.0; [`.claude/docs/memory/ownership/transitions.md`](../../docs/memory/ownership/transitions.md) | — |
| Releasing by hand: `drop x;`, a prefix statement; `free` is removed **without a deprecated alias** and is no longer a keyword | **built** | [`CHANGELOG.md`](../../../CHANGELOG.md) 0.20.0; [`.claude/docs/language/expressions-and-control-flow.md`](../../docs/language/expressions-and-control-flow.md) | — |
| Allocating a buffer: `new T[n]`, zeroed slices; `malloc` is no longer a word of the language, not even in the stdlib | **built** | [`CHANGELOG.md`](../../../CHANGELOG.md) 0.20.0; [`.claude/docs/memory/tiers/dynamic-arrays.md`](../../docs/memory/tiers/dynamic-arrays.md) | — |
| A field owns what its type says: the `own` / `shared` field qualifiers are refused at parse. An unmarked member of a `struct` or an `enum` is **open**, that of a `class` stays private. The C-style `for` is kept | **built** for the first two, **settled** for the last | [`CHANGELOG.md`](../../../CHANGELOG.md) 0.20.0 | — |
| The seven surface refusals: `borrow` word, implicit `self`, `&T` / `ref T` references, `exception` merged into `class`, removal of `new`, mutable `let` by default, `T?` suffix | **refused**, each with its reason | [`surface-refusals-2026-11.md`](surface-refusals-2026-11.md) | — |
| Syntax review v0.23 — fourteen decisions `D1`…`D14` (`var`, `extends`/`implements`, `impl Trait for Type`, strict `==`, single iteration, `if` expression…), checked against the code: three findings are false (a class parameter already read-only, `ArrayList<Point>` accepted, `match` arms in block that yield) | **open** | [`2026-11-23-syntax-review-v0.23.md`](2026-11-23-syntax-review-v0.23.md) | §866 (D2), §869 (D11); the other D numbers: see that file |
| One decider per fact in the HIR passes — writing (`ExprWrite::binding`), aggregate (`aggregate_flow`), opening of a body (`may_be_*_into_call_site`); what remains open (which locals each declares) | **built** for the three, **open** for the rest | [`2026-11-18-deciders-hir-passes.md`](2026-11-18-deciders-hir-passes.md) | — |

The row "rejected review findings" does not copy the detail: each refusal is sent to the page that carries the argument,
and a partial copy would make the register the least complete source of the two — exactly the trap it is meant to close.

## The rule that lets a record in here

A decision deserves a record when **the proposal would survive the decision**: a catalogue still carries it, a user project
will ask for it again, a review will re-list it. A decision that nobody can re-propose does not need a written defence —
the page that describes the mechanism is enough.
