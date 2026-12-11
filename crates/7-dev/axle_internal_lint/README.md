# axle_internal_lint

The `CONVENTIONS.md` invariants, asked of the **syntax tree** instead of the text.

Internal tooling. It reads this repository's Rust sources and enforces this
repository's conventions — it is not a linter for Axle programs, and a user of
the language never runs it.

## Why

`tools/watchdogs/check_*.sh` asks the same questions of the file's characters.
That works until something reformats them, and this repository has paid for it
twice. The raw-builder gate reported OK over a tree full of violations because
it matched a dotted chain on one line and rustfmt splits a long chain across
three — that rule is this crate's `raw-builder-in-codegen`. And the grep that
confined HIR reads to `read/` saw a fraction of the accesses that were live —
that rule is `hir-read-outside-reading-surface`.

The other half is the direction that gets a gate switched off rather than
merely trusted. A text scanner cannot tell a call from a comment or a string
that spells one — the shell gate this crate's `no-unwrap` replaces reported
this repository's own advice string, `"replace .unwrap() with ?"`, as a
`.unwrap()` violation.

A pass here matches a shape in the tree. Reformatting cannot change it, and
prose cannot imitate it. `runtime-module-cycle` asks an import graph the same
way: a `crate::…` spelled in a comment, a doc comment or a string literal is no
edge, because the parse drops the comment and keeps the literal as a token, not
a path. The pass reads `axle_runtime`'s module tree from `lib.rs` (`#[path]`
included) and the paths each file names, with its debt — the mutual pairs already present — in a
`LISTED` table that only shrinks. `hir-module-direction` asks the same graph
of `axle_hir` a different question: each top-level module has a layer, and a
read that goes up one is refused, with no table of exceptions. The graph is `passes/module_graph/`, three
files: `graph.rs` decides which module owns a file and how deep below the crate
root it sits, `mentions.rs` reads the names a file reaches at the root, and
`root_names.rs` attributes a name the root re-exports to the module it comes
from, so `crate::Thing` is the same edge as `crate::b::Thing`. A root glob
brings up names nothing can attribute, and is reported. A `super::` chain that climbs exactly to the root is the
same edge as `crate::` — a top-level module's file, `#[path]`-wired or not, is
one step below the root, so its `super::b` *is* `crate::b` — while a shorter
chain stays inside its own module. A `mod y;` inside an inline `mod x { … }` is
read as rustc reads it: looked for under `x/`, one step deeper per enclosing
block.

A rule whose subject *is* a comment cannot ask the tree, which keeps no
comments. `temporal-marker` scans the text through a lexer of its own
(`passes/no_temporal_marker.rs`): it tracks code, block comments
(nested ones included), strings and raw strings across lines, so a marker after
a closed `/* … */` on the same line is a comment and a `//` inside a raw or
multi-line string is not.

## Shape

One walk and one parse of every `crates/*/*/src/**/*.rs`, shared by every pass
(`corpus.rs`). A pass is handed the whole corpus and appends findings
(`passes/`), because several of the invariants are whole-program questions.

The stdlib's `.axle` sources are parsed too, with the compiler's own front end
(`axle_corpus.rs`), so a rule stated over either language is a rule here: a
`Pass` over the Rust corpus, an `AxlePass` over the `.axle` one.

Excluding test code is structural rather than a line-range guess:
`#[cfg(test)]` is an attribute on an item, so what it guards is never visited,
and production code written *below* such a module still is — the case a
"everything after the first marker" model hid from every gate at once.

## Running

```bash
cargo run -p axle_internal_lint            # the repository
cargo run -p axle_internal_lint -- --list-rules
cargo run -p axle_internal_lint -- --rule no-unwrap
```

Exit 1 on a finding, on a file the parser refused, **and on an empty corpus** —
a clean report over nothing read is not a clean repository.

## Adding a pass

1. A variant on `report::Rule`, with its `CONV-XXX` where a convention states it.
2. A module under `passes/`, registered in `passes::all()` — or, for a rule
   over the `.axle` corpus, in `passes::all_axle()`.
3. Tests in `tests/passes.rs`: source it must reject **and** source it must
   accept, as string literals. Then break the pass and watch the reject half
   fail — a pass that has never been shown to fail is not a gate.

Sources live in the test as `&str`, never as files under `crates/`: a fixture
committed here would be read by this repository's own rules, so a file written
to be wrong would fail rules it was never addressed to.
