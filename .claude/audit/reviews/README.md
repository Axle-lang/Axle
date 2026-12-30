# `reviews/` — the language, seen from a project that uses it

> Last review: 2026-11-29

A review was written **from outside the compiler**: someone had written thousands of lines of Axle and reported what it had cost them. It is the only source of the `audit/` folder that did not come from reading `crates/`, and that is also what made it fragile: **the word of a review does not count, the file it cites counts.** Of the 31 findings of the review seen from smalt, 11 were wrong against the source of the day.

This folder keeps only **what remains to be done**. What the code delivered disappears from the file (`git log`); what the author refused lives in [`../decisions/`](../decisions/); what is wrong is removed. An open finding has its ledger entry, and what an entry cannot carry — the cost measured in a real library, the program that demonstrates an inconsistency — stays here.

## What is here

| File | Date | What it is |
|---|---|---|
| [`LANGUAGE_REVIEW_2026-10-14.md`](LANGUAGE_REVIEW_2026-10-14.md) | 14 Oct. | the synthesis of the first review and its actions still open |
| `LANGUAGE_REVIEW_01` … `04`, `06`, `08` | 14 Oct. | the annexes: syntax, nomenclature, gaps, verbosity, action plan, exceptions |
| [`LANGUAGE_REVIEW_2026-11-03.pdf`](LANGUAGE_REVIEW_2026-11-03.pdf) | 3 Nov. | the RFC-AXLE-2026-11, a static audit of the public doc (`I-01`…`I-26`). **Source** of `§472`, whose table is its readable version: a PDF does not read by search |
| [`axle-surface-syntax-review-2026-11.md`](axle-surface-syntax-review-2026-11.md) | 5 Nov. | the long review of the surface (findings `M-`, `S-`, `X-`, `A-`, `L-`), replayed on the binary |
| [`axle-api-incoherences-2026-11.md`](axle-api-incoherences-2026-11.md) | 5 Nov. | the short version, by example: one pair of code snippets per finding |
| [`language-review-findings-2026-11.md`](language-review-findings-2026-11.md) | 9 Nov. | the verification of the RFC findings against the compiler: the verdict per finding, what the fixes left open, and the open items with their Limits table |
| [`2026-12-29-ownership-branch/`](2026-12-29-ownership-branch/README.md) | 29 Dec. | not a language review: two hostile reviews of the ownership branch, their verdicts, and every program that still leaks |

The annexes of 14 October have been purged of their delivered findings (iteration, generic traits) and re-verified on their perishable points; the rest has not been replayed sentence by sentence.

## Where the findings go

Each finding leaves through one door only (the path is described in [`../README.md`](../README.md)):

- **the ledger**, for what is open: [`roadmap/features.md`](../../roadmap/features.md) `§70…§79`, `§292…§302` (first review), `§472` (the RFC), `§483…§488` (memory surface), `§497…§499` (assert and abort, trait-typed values, breaking-change policy), `§507…§513` (move into the store, non-local optimisations, leaking getter, low level, concurrency, stdlib coherence, type alias); [`roadmap/docs.md`](../../roadmap/docs.md) `§514`;
- **[`../decisions/`](../decisions/)**, for what is settled and not reopened, including [`surface-refusals-2026-11.md`](../decisions/surface-refusals-2026-11.md) (the seven refused proposals);
- **[`../proposals/`](../proposals/)**, for what is designed and not built;
- **`git log`**, for what is delivered.

All open findings have a ledger entry, grouped or their own; `§514` (docs.md) holds the rules that the doc does not write. Do not delete a finding from here without checking that it is there.

## The lesson that survives

**The first workstream of a review is rarely in the compiler.** When the author of a project of this size does not find a feature that exists, the feature is absent from the point of view of the product, and the fix is in [`docs/`](../../../docs/). And the second: a source that is not the compiler, even doubled, does not replace it — `@derive` on a `struct` was judged "accepted and ignored" by three sources, the binary refuses it (`E0012`). And the third: two independent readings of the same corpus can contradict each other because they did not read the same tree (a site deployed against sources, a submodule behind the repository); the measure of a finding carries the tree it read.
